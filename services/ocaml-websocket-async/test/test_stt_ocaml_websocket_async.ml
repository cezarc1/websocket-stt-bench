open! Core
open! Async
module P = Stt_ocaml_websocket_async.Protocol
module S = Stt_ocaml_websocket_async.Session
module Wf = Stt_ocaml_websocket_async.Websocket_frame
module Wh = Stt_ocaml_websocket_async.Websocket_handshake

let test_config =
  { Stt_ocaml_websocket_async.Config.port = 9100
  ; inference_host = "127.0.0.1"
  ; inference_port = 9000
  ; flush_interval_ms = 1000
  ; flush_phase_jitter_ms = 0
  ; cpu_passes = 4
  ; model_delay_ms = 75
  }
;;

let test_start_message_accepts_canonical () =
  let json = Yojson.Safe.from_string {|{"type":"start"}|} in
  match P.Start_message.of_yojson json with
  | Ok msg -> Alcotest.(check string) "type" "start" msg.type_
  | Error msg -> Alcotest.fail msg
;;

let test_start_message_rejects_unknown_fields () =
  let json = Yojson.Safe.from_string {|{"type":"start","extra":true}|} in
  match P.Start_message.of_yojson json with
  | Ok _ -> Alcotest.fail "expected unknown field rejection"
  | Error _ -> ()
;;

let test_partial_serializes_required_shape () =
  let partial : P.Partial.t =
    { type_ = "partial"
    ; oldest_frame_seq = 1
    ; newest_frame_seq = 50
    ; frames = 50
    ; rms = 1.25
    ; zero_crossings = 7
    ; checksum = 42
    ; samples = 16000
    ; transcript = "ok"
    ; audio_bytes = 32000
    ; cpu_passes = 4
    ; model_delay_ms = 75
    ; flush_lateness_ms = 3.5
    ; inflight_model_jobs = 0
    }
  in
  let json = P.Partial.to_yojson partial in
  let obj =
    match json with
    | `Assoc fields -> fields
    | _ -> Alcotest.fail "partial did not serialize to object"
  in
  let keys = obj |> List.map ~f:fst |> List.sort ~compare:String.compare in
  Alcotest.(check int) "field count" 14 (List.length keys);
  List.iter
    [ "type"
    ; "oldest_frame_seq"
    ; "newest_frame_seq"
    ; "frames"
    ; "rms"
    ; "zero_crossings"
    ; "checksum"
    ; "samples"
    ; "transcript"
    ; "audio_bytes"
    ; "cpu_passes"
    ; "model_delay_ms"
    ; "flush_lateness_ms"
    ; "inflight_model_jobs"
    ]
    ~f:(fun key ->
      Alcotest.(check bool)
        (sprintf "has %s" key)
        true
        (List.mem keys key ~equal:String.equal))
;;

let on_binary session len =
  S.on_binary session (Bigstring.create (len + 4)) ~pos:4 ~len ~mask_pos:0
;;

let test_session_accepts_exact_frame_size () =
  let _outbound_reader, outbound = Async.Pipe.create () in
  let inference = Stt_ocaml_websocket_async.Inference.create test_config in
  let session = S.create ~config:test_config ~inference ~outbound in
  Alcotest.(check int) "accepted" 0 (on_binary session P.frame_bytes)
;;

let test_session_rejects_wrong_frame_size () =
  let _outbound_reader, outbound = Async.Pipe.create () in
  let inference = Stt_ocaml_websocket_async.Inference.create test_config in
  let session = S.create ~config:test_config ~inference ~outbound in
  Alcotest.(check int) "close code" 1003 (on_binary session (P.frame_bytes - 1))
;;

let test_runtime_version () =
  Alcotest.(check string)
    "expected stock OCaml"
    "5.4.1"
    Stt_ocaml_websocket_async.Runtime.expected_ocaml_version
;;

let test_websocket_accept_key_vector () =
  Alcotest.(check string)
    "accept key"
    "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    (Wh.accept_key ~key:"dGhlIHNhbXBsZSBub25jZQ==")
;;

let test_websocket_upgrade_validation () =
  let req ?(version = "HTTP/1.1") ?(connection = "keep-alive, Upgrade") () =
    { Stt_ocaml_websocket_async.Http1.meth = "GET"
    ; path = "/ws/stt"
    ; version
    ; headers =
        [ "upgrade", "websocket"
        ; "connection", connection
        ; "sec-websocket-version", "13"
        ; "sec-websocket-key", "key"
        ]
    }
  in
  Alcotest.(check (option string)) "valid" (Some "key") (Wh.upgrade_key (req ()));
  Alcotest.(check (option string))
    "reject http/1.0"
    None
    (Wh.upgrade_key (req ~version:"HTTP/1.0" ()));
  Alcotest.(check (option string))
    "reject substring token"
    None
    (Wh.upgrade_key (req ~connection:"keep-alive, x-upgrade" ()))
;;

let test_server_text_frame_write_shape () =
  let pipe_r, pipe_w = Core_unix.pipe () in
  let writer =
    Async.Writer.create (Async.Fd.create Fifo pipe_w (Info.of_string "ws-test-w"))
  in
  Async.Thread_safe.block_on_async_exn (fun () ->
    Wf.write writer (Wf.text "ok") >>= fun () -> Writer.close writer);
  let got = Bytes.create 4 in
  let reader = Reader.create (Async.Fd.create Fifo pipe_r (Info.of_string "ws-test-r")) in
  let read =
    Async.Thread_safe.block_on_async_exn (fun () ->
      Reader.really_read reader ~len:4 got
      >>| function
      | `Ok -> 4
      | `Eof n -> n)
  in
  Async.Thread_safe.block_on_async_exn (fun () -> Reader.close reader);
  Alcotest.(check int) "bytes read" 4 read;
  Alcotest.(check string) "wire bytes" "\x81\x02ok" (Bytes.to_string got)
;;

module Wc = Stt_ocaml_websocket_async.Websocket_connection

let client_frame ?(fin = true) ?(rsv = 0) ~opcode payload =
  let len = String.length payload in
  let mask = "\x11\x22\x33\x44" in
  let b = Buffer.create (len + 14) in
  Buffer.add_char b (Char.of_int_exn ((if fin then 0x80 else 0) lor rsv lor opcode));
  if len < 126
  then Buffer.add_char b (Char.of_int_exn (0x80 lor len))
  else if len < 65536
  then (
    Buffer.add_char b (Char.of_int_exn (0x80 lor 126));
    Buffer.add_char b (Char.of_int_exn (len lsr 8));
    Buffer.add_char b (Char.of_int_exn (len land 0xFF)))
  else (
    Buffer.add_char b (Char.of_int_exn (0x80 lor 127));
    for i = 7 downto 0 do
      Buffer.add_char b (Char.of_int_exn ((len lsr (8 * i)) land 0xFF))
    done);
  Buffer.add_string b mask;
  String.iteri payload ~f:(fun i c ->
    Buffer.add_char b (Char.of_int_exn (Char.to_int c lxor Char.to_int mask.[i land 3])));
  Buffer.contents b
;;

let start_frame = client_frame ~opcode:1 {|{"type":"start"}|}
let close_frame = client_frame ~opcode:8 ""

let parse_server_frames s =
  let rec go pos acc =
    if pos >= String.length s
    then List.rev acc
    else (
      let opcode = Char.to_int s.[pos] land 0x0F in
      let len = Char.to_int s.[pos + 1] land 0x7F in
      go (pos + 2 + len) ((opcode, String.sub s ~pos:(pos + 2) ~len) :: acc))
  in
  go 0 []
;;

let run_connection input =
  let in_r, in_w = Core_unix.pipe () in
  let out_r, out_w = Core_unix.pipe () in
  let written = Core_unix.write_substring in_w ~buf:input in
  assert (written = String.length input);
  Core_unix.close in_w;
  Async.Thread_safe.block_on_async_exn (fun () ->
    let reader = Reader.create (Fd.create Fifo in_r (Info.of_string "ws-in")) in
    let writer = Writer.create (Fd.create Fifo out_w (Info.of_string "ws-out")) in
    let inference = Stt_ocaml_websocket_async.Inference.create test_config in
    let%bind () = Wc.run ~config:test_config ~inference ~reader ~writer in
    let%bind () = Writer.close writer in
    Reader.close reader);
  Async.Thread_safe.block_on_async_exn (fun () ->
    let reader = Reader.create (Fd.create Fifo out_r (Info.of_string "ws-out-r")) in
    let%bind s = Reader.contents reader in
    let%map () = Reader.close reader in
    parse_server_frames s)
;;

let close_code frames =
  match List.last frames with
  | Some (8, payload) when String.length payload = 2 ->
    (Char.to_int payload.[0] lsl 8) lor Char.to_int payload.[1]
  | _ -> Alcotest.fail "server did not end with a close frame carrying a code"
;;

let check_close name expected input =
  Alcotest.(check int) name expected (close_code (run_connection input))
;;

let pcm = String.init P.frame_bytes ~f:(fun i -> Char.of_int_exn (i land 0xFF))

let test_fragmented_messages_reassemble () =
  (* A fragmented start with an interleaved ping, then a 640-byte frame split 300 + 340. *)
  let input =
    String.concat
      [ client_frame ~fin:false ~opcode:1 {|{"type":|}
      ; client_frame ~opcode:9 "hi"
      ; client_frame ~opcode:0 {|"start"}|}
      ; client_frame ~fin:false ~opcode:2 (String.prefix pcm 300)
      ; client_frame ~opcode:0 (String.drop_prefix pcm 300)
      ; close_frame
      ]
  in
  let frames = run_connection input in
  Alcotest.(check (list int)) "pong then close" [ 10; 8 ] (List.map frames ~f:fst);
  Alcotest.(check string) "pong echoes ping" "hi" (snd (List.hd_exn frames));
  Alcotest.(check int) "normal close" 1000 (close_code frames)
;;

let test_fragmented_wrong_size_closes_1003 () =
  check_close
    "reassembled 641 bytes"
    1003
    (String.concat
       [ start_frame
       ; client_frame ~fin:false ~opcode:2 (String.prefix pcm 300)
       ; client_frame ~opcode:0 (String.drop_prefix pcm 300 ^ "x")
       ])
;;

let test_fragmentation_violations_close_1002 () =
  check_close
    "continuation without a message"
    1002
    (start_frame ^ client_frame ~opcode:0 pcm);
  check_close
    "new data frame mid-message"
    1002
    (String.concat
       [ start_frame
       ; client_frame ~fin:false ~opcode:2 (String.prefix pcm 300)
       ; client_frame ~opcode:2 pcm
       ])
;;

let test_reserved_bits_close_1002 () =
  check_close "RSV1 set" 1002 (start_frame ^ client_frame ~rsv:0x40 ~opcode:2 pcm)
;;

let test_negative_64bit_length_closes_1002 () =
  check_close
    "64-bit length MSB set"
    1002
    (start_frame ^ "\x82\xff\x80\x00\x00\x00\x00\x00\x00\x00\x11\x22\x33\x44")
;;

let test_invalid_first_message_closes_1002 () =
  check_close "non-JSON" 1002 (client_frame ~opcode:1 "not-json");
  check_close "wrong type" 1002 (client_frame ~opcode:1 {|{"type":"stop"}|});
  check_close "binary first" 1002 (client_frame ~opcode:2 pcm)
;;

let test_invalid_frame_sizes_close_1003 () =
  List.iter
    [ 0; 10; P.frame_bytes - 1; P.frame_bytes + 1 ]
    ~f:(fun size ->
      check_close
        (sprintf "%d-byte frame" size)
        1003
        (start_frame ^ client_frame ~opcode:2 (String.make size '\000')))
;;

(* Drives [handle_chunk] the way [Reader.read_one_chunk_at_a_time] does: unconsumed bytes
   stay buffered and are re-offered with the next chunk. *)
let feed chunks =
  let h = Wf.create_header () in
  let frames = ref [] in
  let on_frame buf ~pos =
    let payload = Wf.unmask_to_string buf ~pos ~len:h.payload_len ~mask_pos:(pos - 4) in
    frames := (h.opcode, h.fin, payload) :: !frames;
    0
  in
  let pending = ref "" in
  let stopped = ref None in
  List.iter chunks ~f:(fun chunk ->
    pending := !pending ^ chunk;
    if Option.is_none !stopped && not (String.is_empty !pending)
    then (
      let buf = Bigstring.of_string !pending in
      let len = Bigstring.length buf in
      let result =
        Wf.handle_chunk
          h
          ~on_frame
          ~reject_early:(fun () -> 0)
          ~wait:(fun () -> return ())
          buf
          ~pos:0
          ~len
      in
      match Deferred.peek result with
      | Some `Continue -> pending := ""
      | Some (`Consumed (n, need)) ->
        (match need with
         | `Need k -> assert (n + k > len)
         | `Need_unknown -> ());
        pending := String.drop_prefix !pending n
      | Some (`Stop code) | Some (`Stop_consumed (code, _)) -> stopped := Some code
      | None -> Alcotest.fail "handle_chunk must answer synchronously"));
  List.rev !frames, !stopped
;;

let check_splits ~label stream =
  let expected = feed [ stream ] in
  let n = String.length stream in
  for k = 0 to n do
    let got = feed [ String.prefix stream k; String.drop_prefix stream k ] in
    if not ([%equal: (int * bool * string) list * int option] got expected)
    then Alcotest.failf "%s: split at %d differs" label k
  done;
  let bytewise = feed (List.init n ~f:(fun i -> String.of_char stream.[i])) in
  Alcotest.(check bool)
    (label ^ ": byte-at-a-time matches")
    true
    ([%equal: (int * bool * string) list * int option] bytewise expected);
  expected
;;

let test_split_at_every_offset () =
  let stream =
    String.concat
      [ start_frame
      ; client_frame ~opcode:2 pcm
      ; client_frame ~opcode:9 "ping"
      ; client_frame ~opcode:2 (String.rev pcm)
      ; client_frame ~fin:false ~opcode:2 (String.prefix pcm 100)
      ; client_frame ~opcode:0 (String.drop_prefix pcm 100)
      ; client_frame ~opcode:10 ""
      ; close_frame
      ]
  in
  let frames, stopped = check_splits ~label:"valid stream" stream in
  Alcotest.(check int) "all frames parsed" 8 (List.length frames);
  Alcotest.(check (option int)) "no protocol stop" None stopped;
  let frames, stopped =
    check_splits ~label:"error stream" (stream ^ client_frame ~rsv:0x40 ~opcode:2 pcm)
  in
  Alcotest.(check int) "frames before the bad one" 8 (List.length frames);
  Alcotest.(check (option int)) "RSV stops with 1002" (Some 1002) stopped
;;

(* Feeds the input through [Reader.of_pipe] as separate pipe writes. *)
let run_connection_chunks chunks =
  Async.Thread_safe.block_on_async_exn (fun () ->
    let pr, pw = Pipe.create () in
    List.iter chunks ~f:(Pipe.write_without_pushback pw);
    Pipe.close pw;
    let%bind reader = Reader.of_pipe (Info.of_string "ws-in") pr in
    let out_r, out_w = Pipe.create () in
    let%bind writer, `Closed_and_flushed_downstream flushed =
      Writer.of_pipe (Info.of_string "ws-out") out_w
    in
    let chunks = Pipe.to_list out_r in
    let inference = Stt_ocaml_websocket_async.Inference.create test_config in
    let%bind () = Wc.run ~config:test_config ~inference ~reader ~writer in
    let%bind () = Writer.close writer in
    let%bind () = flushed in
    let%map chunks in
    parse_server_frames (String.concat chunks))
;;

let check_only_close name expected chunks =
  match run_connection_chunks chunks with
  | [ (8, _) ] as frames -> Alcotest.(check int) name expected (close_code frames)
  | frames ->
    Alcotest.failf "%s: expected one close, got %d frames" name (List.length frames)
;;

let test_stop_ignores_later_frames () =
  let tail = client_frame ~opcode:2 pcm ^ client_frame ~opcode:9 "p" ^ close_frame in
  check_only_close "client close" 1000 [ start_frame ^ close_frame ^ tail ];
  check_only_close "wrong size" 1003 [ start_frame ^ client_frame ~opcode:2 "x" ^ tail ];
  check_only_close
    "reserved bit"
    1002
    [ start_frame ^ client_frame ~rsv:0x40 ~opcode:2 pcm ^ tail ]
;;

let test_frame_larger_than_reader_buffer () =
  let frame =
    client_frame ~opcode:1 ({|{"type":"start"|} ^ String.make 200_000 ' ' ^ "}")
  in
  let n = String.length frame in
  let chunks =
    List.init
      ((n + 49_999) / 50_000)
      ~f:(fun i ->
        String.sub frame ~pos:(i * 50_000) ~len:(Int.min 50_000 (n - (i * 50_000))))
  in
  check_only_close
    "normal close"
    1000
    (chunks @ [ client_frame ~opcode:2 pcm; close_frame ])
;;

let test_header_errors_close_before_mask () =
  List.iter
    [ "\x09\x80"; "\x89\xfe\x00\x7e"; "\x82\xff\x80\x00\x00\x00\x00\x00\x00\x00" ]
    ~f:(fun bytes -> check_only_close (String.Hexdump.to_string_hum bytes) 1002 [ bytes ])
;;

let test_oversized_frames_refused_on_header () =
  let header ~byte0 len =
    let b = Bytes.create 14 in
    Bytes.set b 0 byte0;
    Bytes.set b 1 '\xff';
    Stdlib.Bytes.set_int64_be b 2 (Int64.of_int len);
    Bytes.to_string b
  in
  check_only_close "500 MiB text" 1002 [ start_frame ^ header ~byte0:'\x81' (500 lsl 20) ];
  check_only_close
    "500 MiB binary"
    1003
    [ start_frame ^ header ~byte0:'\x82' (500 lsl 20) ];
  check_only_close
    "continuation past 64 KiB"
    1009
    [ start_frame
      ^ client_frame ~fin:false ~opcode:2 "ab"
      ^ header ~byte0:'\x00' (1 lsl 20)
    ]
;;

module FB = Stt_ocaml_websocket_async.Frame_buffer

let pcm_n i = String.init 640 ~f:(fun j -> Char.of_int_exn (((i * 7) + j) land 0xff))
let at i = Time_ns.add Time_ns.epoch (Time_ns.Span.of_int_ms i)

let push fb i =
  let mask = "\x9a\x3c\xe1\x05" in
  let masked =
    String.mapi (pcm_n i) ~f:(fun j c ->
      Char.of_int_exn (Char.to_int c lxor Char.to_int mask.[j land 3]))
  in
  let buf = Bigstring.of_string ("junk!!!" ^ mask ^ masked) in
  FB.push fb ~seq:i ~received_at:(at i) buf ~pos:11 ~len:640 ~mask_pos:7
;;

let check_drain label fb ~first ~last =
  let d = Option.value_exn (FB.drain fb) in
  let expected =
    String.concat (List.init (last - first + 1) ~f:(fun k -> pcm_n (first + k)))
  in
  Alcotest.(check string)
    (label ^ " body")
    expected
    (Stdlib.Bytes.sub_string d.body 0 d.body_len);
  Alcotest.(check (list int))
    (label ^ " seqs and count")
    [ first; last; last - first + 1 ]
    [ d.oldest_seq; d.newest_seq; d.frame_count ];
  Alcotest.(check bool)
    (label ^ " timestamps")
    true
    (Time_ns.equal d.oldest_received_at (at first)
     && Time_ns.equal d.newest_received_at (at last));
  d
;;

let test_frame_buffer () =
  let fb = FB.create () in
  Alcotest.(check bool) "empty drain" true (Option.is_none (FB.drain fb));
  push fb 1;
  push fb 2;
  let d1 = check_drain "first" fb ~first:1 ~last:2 in
  let d1_body = Stdlib.Bytes.sub_string d1.body 0 d1.body_len in
  push fb 3;
  let d2 = check_drain "second" fb ~first:3 ~last:3 in
  Alcotest.(check bool)
    "second batch in the spare buffer"
    false
    (phys_equal d1.body d2.body);
  Alcotest.(check string)
    "in-flight batch untouched"
    d1_body
    (Stdlib.Bytes.sub_string d1.body 0 d1.body_len);
  Alcotest.(check bool) "empty drain between batches" true (Option.is_none (FB.drain fb));
  push fb 4;
  let d3 = check_drain "third" fb ~first:4 ~last:4 in
  Alcotest.(check bool)
    "third batch reuses the first buffer"
    true
    (phys_equal d1.body d3.body);
  for i = 5 to 74 do
    push fb i
  done;
  ignore (check_drain "late flush past 64 frames" fb ~first:5 ~last:74 : FB.drained)
;;

(* The peer vanished: reading pauses until the pong flushes, the write hits EPIPE, and
   [Writer.flushed] would wedge the receive loop; the frames after the ping must still be read. *)
let test_vanished_peer_tears_down () =
  let in_r, in_w = Core_unix.pipe () in
  let out_r, out_w = Core_unix.pipe () in
  Core_unix.close out_r;
  let input = start_frame ^ client_frame ~opcode:9 "hi" ^ client_frame ~opcode:2 pcm in
  let written = Core_unix.write_substring in_w ~buf:input in
  assert (written = String.length input);
  Core_unix.close in_w;
  let outcome =
    Async.Thread_safe.block_on_async_exn (fun () ->
      let reader = Reader.create (Fd.create Fifo in_r (Info.of_string "ws-in")) in
      let writer = Writer.create (Fd.create Fifo out_w (Info.of_string "ws-out")) in
      Writer.set_raise_when_consumer_leaves writer false;
      let inference = Stt_ocaml_websocket_async.Inference.create test_config in
      let%bind outcome =
        Clock_ns.with_timeout
          (Time_ns.Span.of_sec 3.)
          (Wc.run ~config:test_config ~inference ~reader ~writer)
      in
      let%bind () = Writer.close ~force_close:Deferred.unit writer in
      let%map () = Reader.close reader in
      outcome)
  in
  match outcome with
  | `Result () -> ()
  | `Timeout -> Alcotest.fail "connection never tore down after the peer vanished"
;;

let () =
  Command_unix.run
    (Command.basic
       ~summary:"stock OCaml gateway tests"
       (Command.Param.return (fun () ->
          Alcotest.run
            "stt_ocaml_websocket_async"
            [ ( "protocol"
              , [ Alcotest.test_case
                    "Start_message: accepts canonical"
                    `Quick
                    test_start_message_accepts_canonical
                ; Alcotest.test_case
                    "Start_message: rejects unknown fields"
                    `Quick
                    test_start_message_rejects_unknown_fields
                ; Alcotest.test_case
                    "Partial: serializes required shape"
                    `Quick
                    test_partial_serializes_required_shape
                ; Alcotest.test_case
                    "Session: accepts exact frame size"
                    `Quick
                    test_session_accepts_exact_frame_size
                ; Alcotest.test_case
                    "Session: rejects wrong frame size"
                    `Quick
                    test_session_rejects_wrong_frame_size
                ] )
            ; ( "runtime"
              , [ Alcotest.test_case
                    "expected stock OCaml version constant"
                    `Quick
                    test_runtime_version
                ] )
            ; ( "websocket"
              , [ Alcotest.test_case
                    "accept key matches RFC vector"
                    `Quick
                    test_websocket_accept_key_vector
                ; Alcotest.test_case
                    "upgrade validation is token/version strict"
                    `Quick
                    test_websocket_upgrade_validation
                ; Alcotest.test_case
                    "server text frame writes unmasked payload"
                    `Quick
                    test_server_text_frame_write_shape
                ] )
            ; ( "connection"
              , [ Alcotest.test_case
                    "fragmented messages reassemble around control frames"
                    `Quick
                    test_fragmented_messages_reassemble
                ; Alcotest.test_case
                    "reassembled wrong-size binary closes 1003"
                    `Quick
                    test_fragmented_wrong_size_closes_1003
                ; Alcotest.test_case
                    "fragmentation violations close 1002"
                    `Quick
                    test_fragmentation_violations_close_1002
                ; Alcotest.test_case
                    "reserved bits close 1002"
                    `Quick
                    test_reserved_bits_close_1002
                ; Alcotest.test_case
                    "negative 64-bit length closes 1002"
                    `Quick
                    test_negative_64bit_length_closes_1002
                ; Alcotest.test_case
                    "invalid first message closes 1002"
                    `Quick
                    test_invalid_first_message_closes_1002
                ; Alcotest.test_case
                    "invalid frame sizes close 1003"
                    `Quick
                    test_invalid_frame_sizes_close_1003
                ; Alcotest.test_case
                    "parser: split at every offset"
                    `Quick
                    test_split_at_every_offset
                ; Alcotest.test_case
                    "stop ignores later frames"
                    `Quick
                    test_stop_ignores_later_frames
                ; Alcotest.test_case
                    "frame larger than the reader buffer"
                    `Quick
                    test_frame_larger_than_reader_buffer
                ; Alcotest.test_case
                    "header errors close before the mask"
                    `Quick
                    test_header_errors_close_before_mask
                ; Alcotest.test_case
                    "oversized frames refused on header"
                    `Quick
                    test_oversized_frames_refused_on_header
                ; Alcotest.test_case "frame buffer" `Quick test_frame_buffer
                ; Alcotest.test_case
                    "vanished peer still tears down"
                    `Quick
                    test_vanished_peer_tears_down
                ] )
            ])))
;;
