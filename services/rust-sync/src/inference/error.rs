use crate::protocol::{ErrorKind, ErrorStage};

pub(crate) struct InferError {
    pub(crate) stage: ErrorStage,
    pub(crate) kind: ErrorKind,
    pub(crate) message: String,
    pub(crate) status: Option<u16>,
    pub(crate) retryable: bool,
    pub(crate) elapsed_ms: f64,
}

pub(super) fn transport_error(kind: ErrorKind, message: String, elapsed_ms: f64) -> InferError {
    InferError {
        stage: ErrorStage::InferenceRequest,
        kind,
        message,
        status: None,
        retryable: true,
        elapsed_ms,
    }
}

pub(crate) fn timeout_error(elapsed_ms: f64) -> InferError {
    transport_error(
        ErrorKind::Timeout,
        "inference timed out".to_owned(),
        elapsed_ms,
    )
}

pub(super) fn reset_error() -> InferError {
    transport_error(
        ErrorKind::ConnectionReset,
        "inference connection reset".to_owned(),
        0.0,
    )
}

pub(super) fn classify_status(status: u16) -> ErrorKind {
    if status == 429 {
        ErrorKind::Http429
    } else {
        ErrorKind::Http5xx
    }
}

pub(super) fn kind_retryable(kind: ErrorKind) -> bool {
    !matches!(kind, ErrorKind::ParseError)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_status_maps_429_and_everything_else_to_5xx() {
        assert!(matches!(classify_status(429), ErrorKind::Http429));
        assert!(matches!(classify_status(500), ErrorKind::Http5xx));
        assert!(matches!(classify_status(404), ErrorKind::Http5xx));
    }

    #[test]
    fn only_parse_errors_are_not_retryable() {
        assert!(!kind_retryable(ErrorKind::ParseError));
        assert!(kind_retryable(ErrorKind::Http429));
        assert!(kind_retryable(ErrorKind::Timeout));
    }
}
