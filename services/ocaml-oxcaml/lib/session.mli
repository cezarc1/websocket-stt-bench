(** At most one inference request is in flight per connection: the [Mvar] holding the
    capability is empty while one is consumed, so a concurrent flush tick skips. *)

open! Core
open! Async

type t

val create
  :  config:Config.t
  -> inference:Inference.t
  -> diagnostics:Diagnostics.t
  -> session_id:int
  -> outbound:string Pipe.Writer.t
  -> t

(** Returns 0, or 1003 when the frame is not [Protocol.frame_bytes] long. *)
val on_binary : t -> Bigstring.t -> pos:int -> len:int -> mask_pos:int -> int

val run_flush_loop : t -> unit Deferred.t
