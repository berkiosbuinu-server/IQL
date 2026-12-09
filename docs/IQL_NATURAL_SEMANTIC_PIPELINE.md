# IQL Natural — Semantic Pipeline (0.4.0)

IQL Natural now exposes a structured semantic frame before intent creation.

## Pipeline
1. Normalize statement and caller-supplied context.
2. Detect supported language (initial French/English heuristic).
3. Infer domain, action, target, urgency and negation signals.
4. Extract a small vocabulary of typed entity mentions.
5. Record missing slots rather than inventing values.
6. Produce a reviewable intent candidate with evidence and confidence.
7. Persist only through an explicit IQL Core / IDB call.

## API
- `extract_semantic_frame`: deterministic, explainable extraction.
- `interpret_to_candidate`: convert supported statements into a validated candidate.
- `NaturalLanguageProvider`: adapter boundary for local or hosted semantic models.
- `RuleBasedNaturalInterpreter`: conservative fallback.

## Limitations
This release is not a general-purpose natural-language understanding model. The
lexicon is small, language detection is heuristic, entity extraction is
vocabulary-based, and confidence values are engineering heuristics rather than
statistically calibrated probabilities. Production use requires a model
adapter, domain-specific evaluation corpus, confidence calibration and
human-review workflow.
