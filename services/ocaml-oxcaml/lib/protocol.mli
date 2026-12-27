module Error_stage : sig
  type t =
    | Inference_request
    | Inference_response_parse

  val to_wire : t -> string
end

module Error_kind : sig
  type t =
    | Timeout
    | Connection_reset
    | Http_5xx
    | Http_429
    | Parse_error

  val to_wire : t -> string
end

module Start_message : sig
  type t = { type_ : string }

  val of_yojson : Yojson.Safe.t -> (t, string) Result.t
end

module Infer_response : sig
  type t =
    { rms : float
    ; zero_crossings : int
    ; checksum : int
    ; samples : int
    ; transcript : string
    ; audio_bytes : int
    }

  val of_yojson : Yojson.Safe.t -> (t, string) Result.t
end

module Partial : sig
  type t =
    { type_ : string
    ; oldest_frame_seq : int
    ; newest_frame_seq : int
    ; frames : int
    ; rms : float
    ; zero_crossings : int
    ; checksum : int
    ; samples : int
    ; transcript : string
    ; audio_bytes : int
    ; cpu_passes : int
    ; model_delay_ms : int
    ; flush_lateness_ms : float
    ; inflight_model_jobs : int
    }

  val to_yojson : t -> Yojson.Safe.t
  val to_string : t -> string
end

module Error : sig
  type t =
    { type_ : string
    ; stage : Error_stage.t
    ; kind : Error_kind.t
    ; message : string
    ; oldest_frame_seq : int
    ; newest_frame_seq : int
    ; frames : int
    ; audio_bytes : int
    ; oldest_age_ms : float
    ; newest_age_ms : float
    ; flush_lateness_ms : float
    ; inference_elapsed_ms : float option
    ; inflight_gateway_batches : int
    ; gateway_buffer_frames : int
    ; inference_status : int option
    ; retryable : bool
    }

  val to_yojson : t -> Yojson.Safe.t
  val to_string : t -> string
end

(** Every binary frame must be exactly 640 bytes (16 kHz x 20 ms x 2 bytes). *)
val frame_bytes : int
