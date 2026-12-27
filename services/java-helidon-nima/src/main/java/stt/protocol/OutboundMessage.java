package stt.protocol;

public sealed interface OutboundMessage permits PartialMessage, ErrorMessage {}
