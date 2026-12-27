(* The flush loop never forks inference work, so a session has at most one in-flight
   inference request. *)

open! Core
open! Async

type t

val create
  :  config:Config.t
  -> inference:Inference.t
  -> outbound:string Pipe.Writer.t
  -> t

(** Returns 0, or 1003 when the frame is not [Protocol.frame_bytes] long. *)
val on_binary : t -> Bigstring.t -> pos:int -> len:int -> mask_pos:int -> int

val run_flush_loop : t -> unit Deferred.t
