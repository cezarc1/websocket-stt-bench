open! Core

val partial
  :  infer:Protocol.Infer_response.t
  -> oldest_seq:int
  -> newest_seq:int
  -> frame_count:int
  -> flush_lateness_ms:float
  -> cpu_passes:int
  -> model_delay_ms:int
  -> Protocol.Partial.t

val error
  :  err:Inference.error
  -> oldest_seq:int
  -> newest_seq:int
  -> frame_count:int
  -> audio_bytes:int
  -> oldest_age_ms:float
  -> newest_age_ms:float
  -> flush_lateness_ms:float
  -> inference_elapsed_ms:float
  -> gateway_buffer_frames:int
  -> Protocol.Error.t
