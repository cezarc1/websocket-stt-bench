open! Core
open! Async

let close_protocol_error = 1002

let read_start_message payload =
  match Yojson.Safe.from_string payload with
  | exception _ -> Error "first frame: invalid JSON"
  | json ->
    (match Protocol.Start_message.of_yojson json with
     | Ok msg when String.equal msg.type_ "start" -> Ok ()
     | Ok _ -> Error "first frame: type must equal \"start\""
     | Error e -> Error e)
;;

let close_message_too_big = 1009
let max_message_bytes = 1 lsl 20

type fragmented =
  { message_opcode : Websocket_frame.opcode
  ; mutable parts : string list
  ; mutable len : int
  }

type conn =
  { session : Session.t
  ; writer : Writer.t
  ; header : Websocket_frame.header
  ; mutable started : bool
  ; mutable fragments : fragmented option
  }

let close_session writer ~outbound_writer ~code =
  (* Close the pipe first so no data frame is written after our Close frame. *)
  Pipe.close outbound_writer;
  Websocket_frame.write writer (Websocket_frame.close ~code ())
;;

let writer_loop ~outbound_pipe writer =
  Pipe.iter outbound_pipe ~f:(fun payload ->
    if Writer.is_closed writer || Pipe.is_closed outbound_pipe
    then return ()
    else Websocket_frame.write writer (Websocket_frame.text payload))
;;

(* Handlers return 0 to keep reading or the close code to send. *)
let dispatch c (opcode : Websocket_frame.opcode) payload =
  match opcode with
  | Text when not c.started ->
    (match read_start_message payload with
     | Ok () ->
       c.started <- true;
       0
     | Error _ -> close_protocol_error)
  | Text | Continuation | Other _ -> close_protocol_error
  | Binary when not c.started -> close_protocol_error
  | Binary ->
    (* A reassembled message is already unmasked: an all-zero mask leaves it as is. *)
    let len = String.length payload in
    Session.on_binary
      c.session
      (Bigstring.of_string ("\000\000\000\000" ^ payload))
      ~pos:4
      ~len
      ~mask_pos:0
  | Ping ->
    Websocket_frame.write_frame c.writer (Websocket_frame.pong payload);
    Websocket_frame.pause_reading
  | Close ->
    if Websocket_frame.valid_close_payload payload then 1000 else close_protocol_error
  | Pong -> 0
;;

let on_slow_frame c ~fin (opcode : Websocket_frame.opcode) payload =
  match opcode, c.fragments with
  | (Text | Binary), Some _ | Continuation, None -> close_protocol_error
  | (Text | Binary), None when not fin ->
    c.fragments
    <- Some { message_opcode = opcode; parts = [ payload ]; len = String.length payload };
    0
  | Continuation, Some f ->
    f.parts <- payload :: f.parts;
    f.len <- f.len + String.length payload;
    if f.len > max_message_bytes
    then close_message_too_big
    else if not fin
    then 0
    else (
      c.fragments <- None;
      dispatch c f.message_opcode (String.concat (List.rev f.parts)))
  | (Text | Binary | Close | Ping | Pong | Other _), _ -> dispatch c opcode payload
;;

(* The payload-independent refusals of [on_slow_frame], taken before a payload is
   buffered. *)
let reject_early c =
  let h = c.header in
  let binary_size len = if len = Protocol.frame_bytes then 0 else 1003 in
  match Websocket_frame.opcode_of_int h.opcode, c.fragments with
  | (Text | Binary), Some _ | Continuation, None | Other _, _ -> close_protocol_error
  | (Close | Ping | Pong), _ -> 0
  | Text, None -> if h.fin && c.started then close_protocol_error else 0
  | Binary, None ->
    if not h.fin
    then 0
    else if not c.started
    then close_protocol_error
    else binary_size h.payload_len
  | Continuation, Some f ->
    let len = f.len + h.payload_len in
    if len > max_message_bytes
    then close_message_too_big
    else if not h.fin
    then 0
    else (
      match f.message_opcode with
      | Binary when c.started -> binary_size len
      | Text when not c.started -> 0
      | Binary | Text | Continuation | Close | Ping | Pong | Other _ ->
        close_protocol_error)
;;

let on_frame c buf ~pos =
  let h = c.header in
  let mask_pos = pos - 4 in
  if h.opcode = 2 && h.fin && c.started && Option.is_none c.fragments
  then Session.on_binary c.session buf ~pos ~len:h.payload_len ~mask_pos
  else
    on_slow_frame
      c
      ~fin:h.fin
      (Websocket_frame.opcode_of_int h.opcode)
      (Websocket_frame.unmask_to_string buf ~pos ~len:h.payload_len ~mask_pos)
;;

let receive_loop c ~reader ~outbound_writer =
  let handle_chunk =
    Websocket_frame.handle_chunk
      c.header
      ~on_frame:(on_frame c)
      ~reject_early:(fun () -> reject_early c)
      ~wait:(fun () -> Writer.flushed_or_failed_unit c.writer)
  in
  match%bind Reader.read_one_chunk_at_a_time reader ~handle_chunk with
  | `Stopped code -> close_session c.writer ~outbound_writer ~code
  | `Eof | `Eof_with_unconsumed_data _ ->
    Pipe.close outbound_writer;
    return ()
;;

let run ~config ~inference ~diagnostics ~reader ~writer =
  let session_id = Diagnostics.record_session_opened diagnostics in
  let outbound_reader, outbound_writer = Pipe.create () in
  let session =
    Session.create ~config ~inference ~diagnostics ~session_id ~outbound:outbound_writer
  in
  let c =
    { session
    ; writer
    ; header = Websocket_frame.create_header ()
    ; started = false
    ; fragments = None
    }
  in
  let writer_done = writer_loop ~outbound_pipe:outbound_reader writer in
  let flush_done = Session.run_flush_loop session in
  (* Closing the outbound pipe is what stops the flush loop, even if the receive loop
     raises. *)
  let recv_done =
    Monitor.protect
      ~finally:(fun () ->
        Pipe.close outbound_writer;
        return ())
      (fun () -> receive_loop c ~reader ~outbound_writer)
  in
  let%map () = Deferred.all_unit [ recv_done; writer_done; flush_done ] in
  Diagnostics.record_session_closed diagnostics ~session_id
;;
