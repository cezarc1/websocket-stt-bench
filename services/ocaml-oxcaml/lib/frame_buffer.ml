open! Core

(* Payloads are unmasked straight from the reader's buffer into [fill]. [drain] hands
   [fill] to the in-flight request and swaps in [spare]; the drained buffer is refilled
   only after the next drain, which the flush loop runs after that request finished. *)
type t =
  { mutable fill : Bytes.t
  ; mutable spare : Bytes.t
  ; mutable len : int
  ; mutable count : int
  ; mutable oldest_seq : int
  ; mutable newest_seq : int
  ; mutable oldest_received_at : Time_ns.t
  ; mutable newest_received_at : Time_ns.t
  }

let initial_bytes = 64 * Protocol.frame_bytes

let create () =
  { fill = Bytes.create initial_bytes
  ; spare = Bytes.create initial_bytes
  ; len = 0
  ; count = 0
  ; oldest_seq = 0
  ; newest_seq = 0
  ; oldest_received_at = Time_ns.epoch
  ; newest_received_at = Time_ns.epoch
  }
;;

let length t = t.count

let push t ~seq ~received_at src ~pos ~len ~mask_pos =
  if t.len + len > Bytes.length t.fill
  then (
    let next = Bytes.create (Int.max (2 * Bytes.length t.fill) (t.len + len)) in
    Bytes.blit ~src:t.fill ~src_pos:0 ~dst:next ~dst_pos:0 ~len:t.len;
    t.fill <- next);
  Websocket_frame.unmask_into src ~pos ~len ~mask_pos t.fill ~dst_pos:t.len;
  if t.count = 0
  then (
    t.oldest_seq <- seq;
    t.oldest_received_at <- received_at);
  t.len <- t.len + len;
  t.count <- t.count + 1;
  t.newest_seq <- seq;
  t.newest_received_at <- received_at
;;

type drained =
  { body : Bytes.t
  ; body_len : int
  ; frame_count : int
  ; oldest_seq : int
  ; newest_seq : int
  ; oldest_received_at : Time_ns.t
  ; newest_received_at : Time_ns.t
  }

let drain (t : t) : drained option =
  if t.count = 0
  then None
  else (
    let drained =
      { body = t.fill
      ; body_len = t.len
      ; frame_count = t.count
      ; oldest_seq = t.oldest_seq
      ; newest_seq = t.newest_seq
      ; oldest_received_at = t.oldest_received_at
      ; newest_received_at = t.newest_received_at
      }
    in
    t.fill <- t.spare;
    t.spare <- drained.body;
    t.len <- 0;
    t.count <- 0;
    Some drained)
;;
