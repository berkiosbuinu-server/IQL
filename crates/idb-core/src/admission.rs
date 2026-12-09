//! Thread-safe bounded admission control for server-side IDB sessions/requests.
//!
//! A permit is released automatically on drop. This is an in-process primitive;
//! a multi-process deployment must coordinate limits at its gateway or shared
//! admission service.
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmissionLimits {
    pub max_global: usize,
    pub max_per_tenant: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdmissionError { InvalidLimits, GlobalLimit, TenantLimit, Poisoned }
impl fmt::Display for AdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits => f.write_str("admission limits must be positive"),
            Self::GlobalLimit => f.write_str("global concurrent session limit reached"),
            Self::TenantLimit => f.write_str("tenant concurrent session limit reached"),
            Self::Poisoned => f.write_str("admission controller lock is poisoned"),
        }
    }
}
impl std::error::Error for AdmissionError {}

#[derive(Default)]
struct State { global: usize, tenants: HashMap<String, usize> }
struct Inner { limits: AdmissionLimits, state: Mutex<State> }

#[derive(Clone)]
pub struct AdmissionController { inner: Arc<Inner> }

pub struct AdmissionPermit { inner: Arc<Inner>, tenant: String, released: bool }

impl AdmissionController {
    pub fn new(limits: AdmissionLimits) -> Result<Self, AdmissionError> {
        if limits.max_global == 0 || limits.max_per_tenant == 0 { return Err(AdmissionError::InvalidLimits); }
        Ok(Self { inner: Arc::new(Inner { limits, state: Mutex::new(State::default()) }) })
    }

    pub fn acquire(&self, tenant: impl Into<String>) -> Result<AdmissionPermit, AdmissionError> {
        let tenant = tenant.into();
        if tenant.is_empty() { return Err(AdmissionError::TenantLimit); }
        let mut state = self.inner.state.lock().map_err(|_| AdmissionError::Poisoned)?;
        if state.global >= self.inner.limits.max_global { return Err(AdmissionError::GlobalLimit); }
        let tenant_count = state.tenants.get(&tenant).copied().unwrap_or(0);
        if tenant_count >= self.inner.limits.max_per_tenant { return Err(AdmissionError::TenantLimit); }
        state.global += 1;
        *state.tenants.entry(tenant.clone()).or_insert(0) += 1;
        Ok(AdmissionPermit { inner: self.inner.clone(), tenant, released: false })
    }

    pub fn active(&self) -> Result<(usize, usize), AdmissionError> {
        let state = self.inner.state.lock().map_err(|_| AdmissionError::Poisoned)?;
        Ok((state.global, state.tenants.len()))
    }
}

impl AdmissionPermit {
    pub fn tenant(&self) -> &str { &self.tenant }
    pub fn release(mut self) { self.release_inner(); }
    fn release_inner(&mut self) {
        if self.released { return; }
        if let Ok(mut state) = self.inner.state.lock() {
            state.global = state.global.saturating_sub(1);
            if let Some(count) = state.tenants.get_mut(&self.tenant) {
                *count = count.saturating_sub(1);
                if *count == 0 { state.tenants.remove(&self.tenant); }
            }
        }
        self.released = true;
    }
}
impl Drop for AdmissionPermit { fn drop(&mut self) { self.release_inner(); } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn enforces_global_and_per_tenant_limits_and_releases() {
        let c = AdmissionController::new(AdmissionLimits { max_global: 3, max_per_tenant: 2 }).unwrap();
        let a1 = c.acquire("a").unwrap();
        let _a2 = c.acquire("a").unwrap();
        assert!(matches!(c.acquire("a"), Err(AdmissionError::TenantLimit)));
        let _b = c.acquire("b").unwrap();
        assert!(matches!(c.acquire("c"), Err(AdmissionError::GlobalLimit)));
        drop(a1);
        let _c = c.acquire("c").unwrap();
        assert_eq!(c.active().unwrap().0, 3);
    }
    #[test]
    fn rejects_zero_limits() {
        assert!(matches!(AdmissionController::new(AdmissionLimits { max_global: 0, max_per_tenant: 1 }), Err(AdmissionError::InvalidLimits)));
    }
}
