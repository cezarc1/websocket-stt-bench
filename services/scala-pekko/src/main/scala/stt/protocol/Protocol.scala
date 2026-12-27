package stt.protocol

import io.circe.{Decoder, DecodingFailure, Encoder, Json, JsonObject}

object Protocol:
  val FrameBytes: Int = 640
  val PartialType: String = "partial"
  val ErrorType: String = "error"

  val CloseProtocolError: Int = 1002
  val CloseUnsupportedData: Int = 1003
  val ReasonNeedStart: String = "first message must be start"
  val ReasonTextAfterStart: String = "expected binary PCM frames after start"
  val ReasonBadFrameSize: String = "expected 640 byte PCM frame"

enum ErrorStage(val wire: String):
  case InferenceRequest extends ErrorStage("inference_request")
  case InferenceResponseParse extends ErrorStage("inference_response_parse")

object ErrorStage:
  given Encoder[ErrorStage] = Encoder[String].contramap(_.wire)

enum ErrorKind(val wire: String):
  case Timeout extends ErrorKind("timeout")
  case Http5xx extends ErrorKind("http_5xx")
  case Http429 extends ErrorKind("http_429")
  case ConnectionReset extends ErrorKind("connection_reset")
  case ParseError extends ErrorKind("parse_error")

object ErrorKind:
  given Encoder[ErrorKind] = Encoder[String].contramap(_.wire)

final case class StartMessage(`type`: String)

object StartMessage:

  given Decoder[StartMessage] = Decoder.instance { c =>
    val expected = Set("type")
    c.keys match
      case Some(keys) if keys.toSet != expected =>
        Left(DecodingFailure(s"unknown fields: ${(keys.toSet -- expected).mkString(", ")}", c.history))
      case _ =>
        c.downField("type").as[String].flatMap { tpe =>
          if tpe == "start" then Right(StartMessage(tpe))
          else Left(DecodingFailure(s"expected type=start, got $tpe", c.history))
        }
  }

final case class InferResponse(
    rms: Double,
    zeroCrossings: Long,
    checksum: Long,
    samples: Long,
    transcript: String,
    audioBytes: Long
)

object InferResponse:
  private val expectedFields = Set("rms", "zero_crossings", "checksum", "samples", "transcript", "audio_bytes")

  given Decoder[InferResponse] = Decoder.instance { c =>
    c.keys match
      case Some(keys) if keys.toSet != expectedFields =>
        Left(DecodingFailure(s"unknown fields: ${(keys.toSet -- expectedFields).mkString(", ")}", c.history))
      case _ =>
        for
          rms <- c.downField("rms").as[Double]
          zeroCrossings <- c.downField("zero_crossings").as[Long]
          checksum <- c.downField("checksum").as[Long]
          samples <- c.downField("samples").as[Long]
          transcript <- c.downField("transcript").as[String]
          audioBytes <- c.downField("audio_bytes").as[Long]
        yield InferResponse(rms, zeroCrossings, checksum, samples, transcript, audioBytes)
  }

final case class PartialMessage(
    `type`: String,
    oldestFrameSeq: Long,
    newestFrameSeq: Long,
    frames: Int,
    rms: Double,
    zeroCrossings: Long,
    checksum: Long,
    samples: Long,
    transcript: String,
    audioBytes: Long,
    cpuPasses: Int,
    modelDelayMs: Long,
    flushLatenessMs: Double,
    inflightModelJobs: Int
)

object PartialMessage:

  given Encoder.AsObject[PartialMessage] = Encoder.AsObject.instance { p =>
    JsonObject(
      "type" -> Json.fromString(p.`type`),
      "oldest_frame_seq" -> Json.fromLong(p.oldestFrameSeq),
      "newest_frame_seq" -> Json.fromLong(p.newestFrameSeq),
      "frames" -> Json.fromInt(p.frames),
      "rms" -> Json.fromDoubleOrNull(p.rms),
      "zero_crossings" -> Json.fromLong(p.zeroCrossings),
      "checksum" -> Json.fromLong(p.checksum),
      "samples" -> Json.fromLong(p.samples),
      "transcript" -> Json.fromString(p.transcript),
      "audio_bytes" -> Json.fromLong(p.audioBytes),
      "cpu_passes" -> Json.fromInt(p.cpuPasses),
      "model_delay_ms" -> Json.fromLong(p.modelDelayMs),
      "flush_lateness_ms" -> Json.fromDoubleOrNull(p.flushLatenessMs),
      "inflight_model_jobs" -> Json.fromInt(p.inflightModelJobs)
    )
  }

  def of(
      infer: InferResponse,
      oldestSeq: Long,
      newestSeq: Long,
      frames: Int,
      cpuPasses: Int,
      modelDelayMs: Long,
      flushLatenessMs: Double
  ): PartialMessage = PartialMessage(
    `type` = Protocol.PartialType,
    oldestFrameSeq = oldestSeq,
    newestFrameSeq = newestSeq,
    frames = frames,
    rms = infer.rms,
    zeroCrossings = infer.zeroCrossings,
    checksum = infer.checksum,
    samples = infer.samples,
    transcript = infer.transcript,
    audioBytes = infer.audioBytes,
    cpuPasses = cpuPasses,
    modelDelayMs = modelDelayMs,
    flushLatenessMs = flushLatenessMs,
    inflightModelJobs = 0
  )

final case class ErrorMessage(
    `type`: String,
    stage: ErrorStage,
    kind: ErrorKind,
    message: String,
    oldestFrameSeq: Long,
    newestFrameSeq: Long,
    frames: Int,
    audioBytes: Long,
    oldestAgeMs: Double,
    newestAgeMs: Double,
    flushLatenessMs: Double,
    inferenceElapsedMs: Option[Double],
    inflightGatewayBatches: Int,
    gatewayBufferFrames: Int,
    inferenceStatus: Option[Int],
    retryable: Boolean
)

object ErrorMessage:

  given Encoder.AsObject[ErrorMessage] = Encoder.AsObject.instance { e =>
    JsonObject(
      "type" -> Json.fromString(e.`type`),
      "stage" -> Json.fromString(e.stage.wire),
      "kind" -> Json.fromString(e.kind.wire),
      "message" -> Json.fromString(e.message),
      "oldest_frame_seq" -> Json.fromLong(e.oldestFrameSeq),
      "newest_frame_seq" -> Json.fromLong(e.newestFrameSeq),
      "frames" -> Json.fromInt(e.frames),
      "audio_bytes" -> Json.fromLong(e.audioBytes),
      "oldest_age_ms" -> Json.fromDoubleOrNull(e.oldestAgeMs),
      "newest_age_ms" -> Json.fromDoubleOrNull(e.newestAgeMs),
      "flush_lateness_ms" -> Json.fromDoubleOrNull(e.flushLatenessMs),
      "inference_elapsed_ms" -> e.inferenceElapsedMs.fold(Json.Null)(Json.fromDoubleOrNull),
      "inflight_gateway_batches" -> Json.fromInt(e.inflightGatewayBatches),
      "gateway_buffer_frames" -> Json.fromInt(e.gatewayBufferFrames),
      "inference_status" -> e.inferenceStatus.fold(Json.Null)(Json.fromInt),
      "retryable" -> Json.fromBoolean(e.retryable)
    )
  }
