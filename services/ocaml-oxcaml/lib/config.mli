type t =
  { port : int
  ; inference_host : string
  ; inference_port : int
  ; flush_interval_ms : int
  ; flush_phase_jitter_ms : int
  ; cpu_passes : int
  ; model_delay_ms : int
  }

val from_env : unit -> t
val to_string_hum : t -> string
