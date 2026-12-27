open! Core

let partial
  ~(infer : Protocol.Infer_response.t)
  ~oldest_seq
  ~newest_seq
  ~frame_count
  ~flush_lateness_ms
  ~cpu_passes
  ~model_delay_ms
  : Protocol.Partial.t
  =
  { type_ = "partial"
  ; oldest_frame_seq = oldest_seq
  ; newest_frame_seq = newest_seq
  ; frames = frame_count
  ; rms = infer.rms
  ; zero_crossings = infer.zero_crossings
  ; checksum = infer.checksum
  ; samples = infer.samples
  ; transcript = infer.transcript
  ; audio_bytes = infer.audio_bytes
  ; cpu_passes
  ; model_delay_ms
  ; flush_lateness_ms
  ; inflight_model_jobs = 0
  }
;;

let error
  ~(err : Inference.error)
  ~oldest_seq
  ~newest_seq
  ~frame_count
  ~audio_bytes
  ~oldest_age_ms
  ~newest_age_ms
  ~flush_lateness_ms
  ~inference_elapsed_ms
  ~gateway_buffer_frames
  : Protocol.Error.t
  =
  (* [Http_5xx] covers every non-200, non-429 status, so the status itself decides whether
     a 4xx is retryable. *)
  let retryable =
    match err.kind with
    | Protocol.Error_kind.Parse_error -> false
    | Timeout | Connection_reset | Http_429 -> true
    | Http_5xx ->
      (match err.status with
       | Some s -> s >= 500
       | None -> true)
  in
  { type_ = "error"
  ; stage = err.stage
  ; kind = err.kind
  ; message = err.message
  ; oldest_frame_seq = oldest_seq
  ; newest_frame_seq = newest_seq
  ; frames = frame_count
  ; audio_bytes
  ; oldest_age_ms
  ; newest_age_ms
  ; flush_lateness_ms
  ; inference_elapsed_ms = Some inference_elapsed_ms
  ; inflight_gateway_batches = 1
  ; gateway_buffer_frames
  ; inference_status = err.status
  ; retryable
  }
;;
