open! Core
open! Async

let close_protocol_error = 1002
let close_message_too_big = 1009

(* Caps a reassembled fragmented message so an endless fragment stream cannot grow memory. *)
let max_message_bytes = 64 * 1024

let read_start_message payload =
  match Yojson.Safe.from_string payload with
  | exception _ -> Error "first frame: invalid JSON"
  | json ->
    (match Protocol.Start_message.of_yojson json with
     | Ok msg when String.equal msg.type_ "start" -> Ok ()
     | Ok _ -> Error "first frame: type must equal \"start\""
     | Error e -> Error e)
;;

(* [close_sent] fences the writer loop: no data frames may follow our Close (RFC 6455 5.5.1). *)
type conn =
  { session : Session.t
  ; writer : Writer.t
  ; outbound_writer : string Pipe.Writer.t
  ; header : Websocket_frame.header
  ; mutable started : bool
  ; mutable close_sent : bool
  ; mutable fragments : (Websocket_frame.opcode * string list * int) option
  }

let close_session c ~code =
  c.close_sent <- true;
  Pipe.close c.outbound_writer;
  Websocket_frame.write c.writer (Websocket_frame.close ~code ())
;;

let writer_loop ~outbound_pipe c =
  Pipe.iter outbound_pipe ~f:(fun payload ->
    if c.close_sent || Writer.is_closed c.writer
    then return ()
    else Websocket_frame.write c.writer (Websocket_frame.text payload))
;;

(* Handlers return 0 to keep reading or the close code to send. *)
let on_message c (opcode : Websocket_frame.opcode) payload =
  match opcode with
  | Text when not c.started ->
    (match read_start_message payload with
     | Ok () ->
       c.started <- true;
       0
     | Error _ -> close_protocol_error)
  | Binary when c.started ->
    (* A reassembled message is already unmasked: an all-zero mask leaves it as is. *)
    let len = String.length payload in
    Session.on_binary
      c.session
      (Bigstring.of_string ("\000\000\000\000" ^ payload))
      ~pos:4
      ~len
      ~mask_pos:0
  | Text | Binary | Continuation | Close | Ping | Pong | Other _ -> close_protocol_error
;;

let on_slow_frame c ~fin (opcode : Websocket_frame.opcode) payload =
  match opcode, c.fragments with
  (* Control frames may interleave with a fragmented message (RFC 6455 5.4). *)
  | Ping, _ ->
    Websocket_frame.write_frame c.writer (Websocket_frame.pong payload);
    Websocket_frame.pause_reading
  | Pong, _ -> 0
  | Close, _ -> 1000
  | (Text | Binary), None when fin -> on_message c opcode payload
  | (Text | Binary), None ->
    let len = String.length payload in
    if len > max_message_bytes
    then close_message_too_big
    else (
      c.fragments <- Some (opcode, [ payload ], len);
      0)
  | Continuation, Some (opcode, parts, len) ->
    let len = len + String.length payload in
    if len > max_message_bytes
    then close_message_too_big
    else if fin
    then (
      c.fragments <- None;
      on_message c opcode (String.concat (List.rev (payload :: parts))))
    else (
      c.fragments <- Some (opcode, payload :: parts, len);
      0)
  | (Text | Binary), Some _ | Continuation, None | Other _, _ -> close_protocol_error
;;

(* The payload-independent refusals of [on_slow_frame], taken before a payload is buffered. *)
let reject_early c =
  let h = c.header in
  let message (opcode : Websocket_frame.opcode) len =
    match opcode with
    | Text when not c.started -> 0
    | Binary when c.started -> if len = Protocol.frame_bytes then 0 else 1003
    | Text | Binary | Continuation | Close | Ping | Pong | Other _ -> close_protocol_error
  in
  match Websocket_frame.opcode_of_int h.opcode, c.fragments with
  | (Ping | Pong | Close), _ -> 0
  | ((Text | Binary) as opcode), None when h.fin -> message opcode h.payload_len
  | (Text | Binary), None ->
    if h.payload_len > max_message_bytes then close_message_too_big else 0
  | Continuation, Some (opcode, _, len) ->
    let len = len + h.payload_len in
    if len > max_message_bytes
    then close_message_too_big
    else if h.fin
    then message opcode len
    else 0
  | (Text | Binary), Some _ | Continuation, None | Other _, _ -> close_protocol_error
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

let receive_loop c ~reader =
  let handle_chunk =
    Websocket_frame.handle_chunk
      c.header
      ~on_frame:(on_frame c)
      ~reject_early:(fun () -> reject_early c)
      ~wait:(fun () -> Writer.flushed_or_failed_unit c.writer)
  in
  match%bind Reader.read_one_chunk_at_a_time reader ~handle_chunk with
  | `Stopped code -> close_session c ~code
  | `Eof | `Eof_with_unconsumed_data _ ->
    Pipe.close c.outbound_writer;
    return ()
;;

let run ~config ~inference ~reader ~writer =
  let outbound_reader, outbound_writer = Pipe.create () in
  let session = Session.create ~config ~inference ~outbound:outbound_writer in
  let c =
    { session
    ; writer
    ; outbound_writer
    ; header = Websocket_frame.create_header ()
    ; started = false
    ; close_sent = false
    ; fragments = None
    }
  in
  let writer_done = writer_loop ~outbound_pipe:outbound_reader c in
  (* Not awaited: waiting on a mid-sleep or mid-inference flush loop would delay the close. *)
  don't_wait_for (Session.run_flush_loop session);
  (* Close the outbound pipe even if the receive loop raises; that stops the writer and
       flush loops. *)
  let recv_done =
    Monitor.protect
      ~finally:(fun () ->
        Pipe.close outbound_writer;
        return ())
      (fun () -> receive_loop c ~reader)
  in
  Deferred.all_unit [ recv_done; writer_done ]
;;
