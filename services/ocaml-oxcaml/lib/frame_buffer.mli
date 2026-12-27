open! Core

type t

type drained =
  { body : Bytes.t
  ; body_len : int
  ; frame_count : int
  ; oldest_seq : int
  ; newest_seq : int
  ; oldest_received_at : Time_ns.t
  ; newest_received_at : Time_ns.t
  }

val create : unit -> t
val length : t -> int

val push
  :  t
  -> seq:int
  -> received_at:Time_ns.t
  -> Bigstring.t
  -> pos:int
  -> len:int
  -> mask_pos:int
  -> unit

val drain : t -> drained option
