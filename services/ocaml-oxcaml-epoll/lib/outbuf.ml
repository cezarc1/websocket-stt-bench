type t =
  { mutable out : Bytes.t
  ; mutable out_pos : int
  ; mutable out_len : int
  }

let create cap = { out = Bytes.create cap; out_pos = 0; out_len = 0 }
let out_pending b = b.out_pos < b.out_len

let out_compact b =
  if b.out_pos > 0
  then (
    if b.out_pos < b.out_len
    then Bytes.blit b.out b.out_pos b.out 0 (b.out_len - b.out_pos);
    b.out_len <- b.out_len - b.out_pos;
    b.out_pos <- 0)
;;

let out_ensure b extra =
  out_compact b;
  let need = b.out_len + extra in
  if need > Bytes.length b.out
  then (
    let next_len = ref (max 1 (Bytes.length b.out * 2)) in
    while !next_len < need do
      next_len := !next_len * 2
    done;
    let next = Bytes.create !next_len in
    Bytes.blit b.out 0 next 0 b.out_len;
    b.out <- next)
;;

let out_add_string b s =
  let len = String.length s in
  out_ensure b len;
  Bytes.blit_string s 0 b.out b.out_len len;
  b.out_len <- b.out_len + len
;;

let out_add_char b c =
  out_ensure b 1;
  Bytes.set b.out b.out_len c;
  b.out_len <- b.out_len + 1
;;

let out_add_ws_frame b opcode payload =
  out_ensure b (Ws.frame_len payload);
  let wrote = Ws.write_frame opcode payload b.out b.out_len in
  b.out_len <- b.out_len + wrote
;;

let out_add_text_generated b write_payload =
  out_compact b;
  out_ensure b 10;
  let frame_start = b.out_len in
  b.out_len <- b.out_len + 10;
  let payload_start = b.out_len in
  write_payload ();
  let payload_len = b.out_len - payload_start in
  let header_len = Ws.write_header Ws.Text payload_len b.out frame_start in
  if header_len <> 10
  then Bytes.blit b.out payload_start b.out (frame_start + header_len) payload_len;
  b.out_len <- frame_start + header_len + payload_len
;;
