open! Core
open! Async

type opcode =
  | Continuation
  | Text
  | Binary
  | Close
  | Ping
  | Pong
  | Other of int

type t =
  { fin : bool
  ; opcode : opcode
  ; payload : string
  }

let opcode_of_int = function
  | 0 -> Continuation
  | 1 -> Text
  | 2 -> Binary
  | 8 -> Close
  | 9 -> Ping
  | 10 -> Pong
  | n -> Other n
;;

let opcode_to_int = function
  | Continuation -> 0
  | Text -> 1
  | Binary -> 2
  | Close -> 8
  | Ping -> 9
  | Pong -> 10
  | Other n -> n
;;

let protocol_error = 1002

type header =
  { mutable fin : bool
  ; mutable opcode : int
  ; mutable header_len : int
  ; mutable payload_len : int
  }

let create_header () = { fin = false; opcode = 0; header_len = 0; payload_len = 0 }

let parse_header (h : header) buf ~pos ~len =
  if len < 2
  then `Need_more
  else (
    let byte0 = Char.to_int (Bigstring.get buf pos) in
    let byte1 = Char.to_int (Bigstring.get buf (pos + 1)) in
    let fin = byte0 land 0x80 <> 0 in
    let opcode = byte0 land 0x0F in
    let base_len = byte1 land 0x7F in
    let ext = if base_len < 126 then 0 else if base_len = 126 then 2 else 8 in
    if byte0 land 0x70 <> 0
    then `Error "reserved bits set"
    else if byte1 land 0x80 = 0
    then `Error "client frame not masked"
    else if opcode >= 0x8 && (base_len > 125 || not fin)
    then `Error "invalid control frame"
    else if len < 2 + ext
    then `Need_more
    else (
      let payload_len =
        if base_len < 126
        then base_len
        else if base_len = 126
        then Bigstring.get_uint16_be buf ~pos:(pos + 2)
        else (
          (* RFC 6455 5.2: the MSB must be 0; [_trunc] would drop it, so test it first. *)
          let full = Bigstring.get_int64_be_trunc buf ~pos:(pos + 2) in
          if Char.to_int (Bigstring.get buf (pos + 2)) land 0x80 <> 0
             || full < 0
             || full > 1 lsl 30
          then -1
          else full)
      in
      if payload_len < 0
      then `Error "frame too large"
      else if len < 2 + ext + 4
      then `Need_more
      else (
        h.fin <- fin;
        h.opcode <- opcode;
        h.header_len <- 2 + ext + 4;
        h.payload_len <- payload_len;
        `Ok)))
;;

let unmask_into src ~pos ~len ~mask_pos dst ~dst_pos =
  for i = 0 to len - 1 do
    let m = Char.to_int (Bigstring.unsafe_get src (mask_pos + (i land 3))) in
    let b = Char.to_int (Bigstring.unsafe_get src (pos + i)) lxor m in
    Bytes.unsafe_set dst (dst_pos + i) (Char.unsafe_of_int b)
  done
;;

let unmask_to_string src ~pos ~len ~mask_pos =
  let out = Bytes.create len in
  unmask_into src ~pos ~len ~mask_pos out ~dst_pos:0;
  Bytes.unsafe_to_string ~no_mutation_while_string_reachable:out
;;

let continue_chunk = return `Continue
let pause_reading = -1

(* Parses every complete frame in the chunk synchronously. [on_frame] gets the payload
   position (mask at [pos - 4]) and returns 0 to go on, [pause_reading] to resume only
   after [wait ()], or a close code. [reject_early] decides an incomplete frame from its
   header alone (0 or a close code), so a frame that will be refused is not buffered. *)
let handle_chunk (h : header) ~on_frame ~reject_early ~wait buf ~pos ~len =
  let rec loop consumed =
    let frame_pos = pos + consumed in
    let avail = len - consumed in
    match parse_header h buf ~pos:frame_pos ~len:avail with
    | `Error _ -> return (`Stop_consumed (protocol_error, consumed))
    | `Need_more -> return (`Consumed (consumed, `Need_unknown))
    | `Ok ->
      let total = h.header_len + h.payload_len in
      if avail < total
      then (
        match reject_early () with
        | 0 -> return (`Consumed (consumed, `Need total))
        | code -> return (`Stop_consumed (code, consumed)))
      else (
        match on_frame buf ~pos:(frame_pos + h.header_len) with
        | 0 -> if total = avail then continue_chunk else loop (consumed + total)
        | code when code = pause_reading ->
          wait ()
          >>= fun () -> if total = avail then continue_chunk else loop (consumed + total)
        | code -> return (`Stop_consumed (code, consumed + total)))
  in
  loop 0
;;

let write_frame writer (t : t) =
  let payload_len = String.length t.payload in
  let byte0 = (if t.fin then 0x80 else 0) lor (opcode_to_int t.opcode land 0x0F) in
  let header =
    if payload_len < 126
    then (
      let h = Bytes.create 2 in
      Bytes.set h 0 (Char.of_int_exn byte0);
      Bytes.set h 1 (Char.of_int_exn payload_len);
      h)
    else if payload_len < 65536
    then (
      let h = Bytes.create 4 in
      Bytes.set h 0 (Char.of_int_exn byte0);
      Bytes.set h 1 (Char.of_int_exn 126);
      Stdlib.Bytes.set_uint16_be h 2 payload_len;
      h)
    else (
      let h = Bytes.create 10 in
      Bytes.set h 0 (Char.of_int_exn byte0);
      Bytes.set h 1 (Char.of_int_exn 127);
      Stdlib.Bytes.set_int64_be h 2 (Int64.of_int payload_len);
      h)
  in
  Writer.write_bytes writer header;
  Writer.write writer t.payload
;;

let write writer t =
  write_frame writer t;
  (* [Writer.flushed] never resolves once the peer is gone, which would wedge the loops. *)
  Writer.flushed_or_failed_unit writer
;;

let text payload = { fin = true; opcode = Text; payload }
let binary payload = { fin = true; opcode = Binary; payload }
let pong payload = { fin = true; opcode = Pong; payload }

let close ?(code = 1000) () =
  let payload = Bytes.create 2 in
  Stdlib.Bytes.set_uint16_be payload 0 code;
  { fin = true; opcode = Close; payload = Bytes.to_string payload }
;;

let valid_close_payload payload =
  match String.length payload with
  | 0 -> true
  | 1 -> false
  | _ ->
    let code = (Char.to_int payload.[0] lsl 8) lor Char.to_int payload.[1] in
    (code >= 1000 && code <= 1014 && not (code >= 1004 && code <= 1006))
    || (code >= 3000 && code <= 4999)
;;
