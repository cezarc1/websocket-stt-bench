open Types
open Conn_io

let record_batch_frame (c : conn) received_ms =
  c.seq <- c.seq + 1;
  if c.batch_frames = 0
  then (
    c.batch_oldest_seq <- c.seq;
    c.batch_oldest_ms <- received_ms);
  c.batch_newest_seq <- c.seq;
  c.batch_newest_ms <- received_ms;
  c.batch_frames <- c.batch_frames + 1
;;

let record_pcm (c : conn) payload =
  let received_ms = now_ms () in
  record_batch_frame c received_ms;
  Dynbuf.append_string c.pcm payload
;;

let record_pcm_masked (c : conn) src payload_pos mask_pos =
  let received_ms = now_ms () in
  record_batch_frame c received_ms;
  Dynbuf.ensure c.pcm P.frame_bytes;
  Mask.copy_unmasked_640 src ~payload_pos ~mask_pos c.pcm.data ~dst_pos:c.pcm.len;
  c.pcm.len <- c.pcm.len + P.frame_bytes
;;

let consume_input (c : conn) n = Dynbuf.consume_prefix c.input n

let fixed_binary_640_at (c : conn) pos =
  c.started
  && c.input.len - pos >= 648
  && Char.code (Bytes.get c.input.data pos) = 0x82
  && Char.code (Bytes.get c.input.data (pos + 1)) = 0xfe
  && Bytes.get_uint16_be c.input.data (pos + 2) = P.frame_bytes
;;

let consume_fast_binary_640_run (c : conn) =
  let rec loop pos =
    if fixed_binary_640_at c pos
    then (
      record_pcm_masked c c.input.data (pos + 8) (pos + 4);
      loop (pos + 648))
    else pos
  in
  let consumed = loop 0 in
  if consumed > 0
  then (
    consume_input c consumed;
    true)
  else false
;;

let rec process_frames (s : server) (c : conn) =
  if c.closed
  then ()
  else if consume_fast_binary_640_run c
  then process_frames s c
  else (
    match Ws.parse_one c.input.data ~pos:0 ~len:c.input.len with
    | Error _ -> enqueue_close s c 1002
    | Ok None -> ()
    | Ok (Some (frame, next)) ->
      consume_input c next;
      (match frame.opcode with
       | (Ws.Text | Ws.Binary) when not frame.fin ->
         (* Fragmentation is outside the benchmark protocol; accepting the first fragment
            would admit a message whose total size is not one start/640-byte frame. *)
         enqueue_close s c 1002
       | Ws.Text when not c.started ->
         (match P.start_message_ok frame.payload with
          | Ok () ->
            c.started <- true;
            process_frames s c
          | Error _ -> enqueue_close s c 1002)
       | Ws.Text -> enqueue_close s c 1002
       | Ws.Binary when not c.started -> enqueue_close s c 1002
       | Ws.Binary ->
         if String.length frame.payload = P.frame_bytes
         then (
           record_pcm c frame.payload;
           process_frames s c)
         else enqueue_close s c 1003
       | Ws.Ping ->
         enqueue_raw s c (Ws.pong frame.payload);
         process_frames s c
       | Ws.Pong -> process_frames s c
       | Ws.Close ->
         (* The benchmark only requires a normal close response; it does not echo client
            close codes. *)
         enqueue_final s c (Ws.close ~code:1000 ())
       | Ws.Continuation | Ws.Other _ ->
         (* Fragmentation is outside the benchmark protocol. *)
         enqueue_close s c 1002))
;;

let process_http (s : server) (c : conn) =
  match Http_inbound.parse_request c.input.data c.input.len with
  | Http_inbound.Incomplete -> if c.input.len > 16 * 1024 then close_conn s c
  | Http_inbound.Request req ->
    consume_input c req.head_len;
    (match Http_inbound.route req with
     | Http_inbound.Respond response -> enqueue_final s c response
     | Http_inbound.Upgrade response ->
       c.state <- Open;
       enqueue_raw s c response;
       process_frames s c)
;;

let read_conn (s : server) (c : conn) =
  let rec loop () =
    match Unix.read c.fd c.read_scratch 0 (Bytes.length c.read_scratch) with
    | 0 -> close_conn s c
    | n ->
      Dynbuf.append_bytes c.input c.read_scratch 0 n;
      if n = Bytes.length c.read_scratch then loop ()
    | exception Unix.Unix_error ((Unix.EAGAIN | Unix.EWOULDBLOCK), _, _) -> ()
    | exception Unix.Unix_error (Unix.EINTR, _, _) -> loop ()
    | exception Unix.Unix_error _ -> close_conn s c
  in
  loop ();
  if not c.closed
  then (
    match c.state with
    | Handshake -> process_http s c
    | Open -> process_frames s c)
;;
