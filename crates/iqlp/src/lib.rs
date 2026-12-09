//! IQLP/1 transport envelope and bounded stream processing. The IDB TCP server adapter lives in `idb-server`; TLS is provided by deployment infrastructure in this milestone.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request { pub protocol:String, #[serde(rename="type")] pub message_type:String, pub request_id:String, pub operation:String, #[serde(default)] pub payload:Value, #[serde(default, skip_serializing_if="Value::is_null")] pub auth:Value }
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response { pub protocol:String, #[serde(rename="type")] pub message_type:String, pub request_id:String, pub ok:bool, #[serde(skip_serializing_if="Option::is_none")] pub result:Option<Value>, #[serde(skip_serializing_if="Option::is_none")] pub error:Option<ProtocolErrorBody> }
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtocolErrorBody { pub code:String, pub message:String }
#[derive(Debug, Error)]
pub enum IqlpError { #[error("invalid IQLP/1 envelope: {0}")] Invalid(String), #[error("JSON error: {0}")] Json(#[from] serde_json::Error) }
pub fn encode_line<T:Serialize>(value:&T)->Result<Vec<u8>,IqlpError>{let mut bytes=serde_json::to_vec(value)?;bytes.push(b'\n');Ok(bytes)}
pub const PROTOCOL_VERSION: &str = "IQLP/1";
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
pub const MAX_REQUEST_ID_BYTES: usize = 128;
pub const MAX_OPERATION_BYTES: usize = 128;

pub fn decode_request(line:&[u8])->Result<Request,IqlpError>{
    if line.len() > MAX_FRAME_BYTES {
        return Err(IqlpError::Invalid(format!("frame exceeds {MAX_FRAME_BYTES} bytes")));
    }
    let req:Request=serde_json::from_slice(line)?;
    if req.protocol!=PROTOCOL_VERSION || req.message_type!="request" || req.request_id.trim().is_empty() || req.operation.trim().is_empty(){
        return Err(IqlpError::Invalid("protocol, type, request_id and operation are required".into()))
    }
    if req.request_id.len()>MAX_REQUEST_ID_BYTES || req.operation.len()>MAX_OPERATION_BYTES {
        return Err(IqlpError::Invalid("request_id or operation exceeds protocol limit".into()));
    }
    Ok(req)
}

pub fn validate_response(response:&Response)->Result<(),IqlpError>{
    if response.protocol!=PROTOCOL_VERSION || response.message_type!="response" || response.request_id.trim().is_empty() {
        return Err(IqlpError::Invalid("invalid response envelope".into()));
    }
    if response.ok && response.error.is_some() {
        return Err(IqlpError::Invalid("successful response cannot contain an error".into()));
    }
    if !response.ok && response.error.is_none() {
        return Err(IqlpError::Invalid("failed response must contain an error".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decodes_valid_request() {
        let req=decode_request(br#"{"protocol":"IQLP/1","type":"request","request_id":"r1","operation":"intent.get","payload":{}}"#).unwrap();
        assert_eq!(req.operation,"intent.get");
    }
    #[test]
    fn rejects_oversized_frame() {
        let frame=vec![b' ';MAX_FRAME_BYTES+1];
        assert!(decode_request(&frame).is_err());
    }
    #[test]
    fn rejects_response_with_inconsistent_status() {
        let response=Response { protocol:PROTOCOL_VERSION.into(), message_type:"response".into(),
            request_id:"r1".into(), ok:true, result:None,
            error:Some(ProtocolErrorBody{code:"bad".into(),message:"bad".into()}) };
        assert!(validate_response(&response).is_err());
    }
}


/// Server-side request dispatch and bounded IQLP/1 stream processing.
pub mod server {
    use crate::{
        decode_request, encode_line, ProtocolErrorBody, Request, Response,
        PROTOCOL_VERSION, MAX_FRAME_BYTES,
    };
    use serde_json::Value;
    use std::io::{self, BufRead, Write};

    /// Application boundary for IQLP operations. Implementations own
    /// authentication, authorization, business logic and database access.
    pub trait RequestHandler {
        fn handle(&mut self, request: &Request) -> Result<Value, ProtocolErrorBody>;
    }

    fn response(request_id: String, result: Result<Value, ProtocolErrorBody>) -> Response {
        match result {
            Ok(value) => Response {
                protocol: PROTOCOL_VERSION.into(),
                message_type: "response".into(),
                request_id,
                ok: true,
                result: Some(value),
                error: None,
            },
            Err(error) => Response {
                protocol: PROTOCOL_VERSION.into(),
                message_type: "response".into(),
                request_id,
                ok: false,
                result: None,
                error: Some(error),
            },
        }
    }

    /// Reads exactly one newline-delimited frame without allowing the buffer
    /// to grow beyond the protocol frame limit.
    fn read_bounded_frame<R: BufRead>(reader: &mut R, frame: &mut Vec<u8>) -> io::Result<bool> {
        frame.clear();
        loop {
            let available = reader.fill_buf()?;
            if available.is_empty() {
                return Ok(!frame.is_empty());
            }
            let newline = available.iter().position(|byte| *byte == b'\n');
            let take = newline.map(|index| index + 1).unwrap_or(available.len());
            if frame.len() + take > MAX_FRAME_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "IQLP frame exceeds configured maximum",
                ));
            }
            frame.extend_from_slice(&available[..take]);
            reader.consume(take);
            if newline.is_some() {
                return Ok(true);
            }
        }
    }

    /// Serve requests from any buffered reader/writer pair. Multiple requests
    /// are handled sequentially; each request receives one correlated response.
    /// This is the reusable protocol server core used by TCP adapters.
    pub fn serve_stream<R: BufRead, W: Write, H: RequestHandler>(
        reader: &mut R,
        writer: &mut W,
        handler: &mut H,
    ) -> io::Result<usize> {
        let mut handled = 0usize;
        let mut frame = Vec::new();
        loop {
            match read_bounded_frame(reader, &mut frame) {
                Ok(false) => return Ok(handled),
                Ok(true) => {}
                Err(error) => {
                    let response = response(
                        "invalid".into(),
                        Err(ProtocolErrorBody {
                            code: "BAD_REQUEST".into(),
                            message: error.to_string(),
                        }),
                    );
                    writer.write_all(&encode_line(&response).map_err(|e| {
                        io::Error::new(io::ErrorKind::InvalidData, e.to_string())
                    })?)?;
                    writer.flush()?;
                    return Err(error);
                }
            }

            let decoded = decode_request(&frame);
            let outgoing = match decoded {
                Ok(request) => {
                    let id = request.request_id.clone();
                    response(id, handler.handle(&request))
                }
                Err(error) => response(
                    "invalid".into(),
                    Err(ProtocolErrorBody {
                        code: "BAD_REQUEST".into(),
                        message: error.to_string(),
                    }),
                ),
            };
            writer.write_all(&encode_line(&outgoing).map_err(|e| {
                io::Error::new(io::ErrorKind::InvalidData, e.to_string())
            })?)?;
            writer.flush()?;
            handled += 1;
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::io::Cursor;

        struct Echo;
        impl RequestHandler for Echo {
            fn handle(&mut self, request: &Request) -> Result<Value, ProtocolErrorBody> {
                Ok(serde_json::json!({
                    "operation": request.operation,
                    "payload": request.payload
                }))
            }
        }

        #[test]
        fn serves_multiple_correlated_requests() {
            let input = concat!(
                "{\"protocol\":\"IQLP/1\",\"type\":\"request\",\"request_id\":\"a\",\"operation\":\"ping\",\"payload\":{}}\n",
                "{\"protocol\":\"IQLP/1\",\"type\":\"request\",\"request_id\":\"b\",\"operation\":\"echo\",\"payload\":{\"x\":1}}\n"
            );
            let mut reader = Cursor::new(input.as_bytes());
            let mut output = Vec::new();
            let count = serve_stream(&mut reader, &mut output, &mut Echo).unwrap();
            assert_eq!(count, 2);
            let lines: Vec<_> = output.split(|byte| *byte == b'\n').filter(|line| !line.is_empty()).collect();
            let first: Response = serde_json::from_slice(lines[0]).unwrap();
            let second: Response = serde_json::from_slice(lines[1]).unwrap();
            assert_eq!(first.request_id, "a");
            assert_eq!(second.request_id, "b");
            assert!(first.ok && second.ok);
        }

        #[test]
        fn rejects_oversized_stream_frame() {
            let input = vec![b'x'; MAX_FRAME_BYTES + 2];
            let mut reader = Cursor::new(input);
            let mut output = Vec::new();
            assert!(serve_stream(&mut reader, &mut output, &mut Echo).is_err());
            assert!(!output.is_empty());
        }
    }
}
