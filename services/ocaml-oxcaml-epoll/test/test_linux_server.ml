module Epoll = Stt_ocaml_oxcaml_epoll_linux.Epoll
module Config = Stt_ocaml_oxcaml_epoll_linux.Config
module Server = Stt_ocaml_oxcaml_epoll_linux.Server
module Types = Stt_ocaml_oxcaml_epoll_linux.Types
module Conn_io = Stt_ocaml_oxcaml_epoll_linux.Conn_io
module Frames = Stt_ocaml_oxcaml_epoll_linux.Frames
module Http_slot = Stt_ocaml_oxcaml_epoll_linux.Http_slot
module Infer_pool = Stt_ocaml_oxcaml_epoll_linux.Infer_pool
module Timers = Stt_ocaml_oxcaml_epoll_linux.Timers
module Dynbuf = Stt_ocaml_oxcaml_epoll.Dynbuf
module Int_stack = Stt_ocaml_oxcaml_epoll.Int_stack
module Ws = Stt_ocaml_oxcaml_epoll.Ws

let config ?(inference_port = 1) clients : Config.t =
  { port = 0
  ; inference_host = "127.0.0.1"
  ; inference_port
  ; inference_http_clients = clients
  ; cpu_passes = 4
  ; model_delay_ms = 75
  ; flush_interval_ms = 1000
  ; flush_phase_jitter_ms = 0
  }
;;

let close_quiet fd =
  try Unix.close fd with
  | Unix.Unix_error _ -> ()
;;

let cleanup_server (s : Types.server) =
  close_quiet s.listener;
  Array.iter
    (fun (slot : Types.slot) ->
      match slot.fd with
      | None -> ()
      | Some fd -> close_quiet fd)
    s.slots;
  Hashtbl.iter (fun _ (c : Types.conn) -> close_quiet c.fd) s.conns
;;

let with_server ?inference_port clients f =
  let s = Server.create_server (config ?inference_port clients) in
  Fun.protect ~finally:(fun () -> cleanup_server s) (fun () -> f s)
;;

let pop_free_slot (s : Types.server) =
  match Int_stack.pop s.free_slots with
  | Some idx -> idx
  | None -> Alcotest.fail "expected free slot"
;;

let contains haystack needle =
  let hlen = String.length haystack in
  let nlen = String.length needle in
  let rec loop i =
    i + nlen <= hlen && (String.sub haystack i nlen = needle || loop (i + 1))
  in
  nlen = 0 || loop 0
;;

let write_all fd data =
  let rec loop pos =
    if pos < String.length data
    then (
      let wrote = Unix.write_substring fd data pos (String.length data - pos) in
      if wrote = 0 then Alcotest.fail "socket write returned zero";
      loop (pos + wrote))
  in
  loop 0
;;

let create_closed_pending_conn s =
  let conn_peer, conn_fd = Unix.socketpair Unix.PF_UNIX Unix.SOCK_STREAM 0 in
  close_quiet conn_peer;
  let conn = Conn_io.create_conn s conn_fd in
  conn.closed <- true;
  let pending : Types.pending =
    { oldest_seq = 1
    ; newest_seq = 1
    ; oldest_ms = 0.0
    ; newest_ms = 0.0
    ; frames = 1
    ; audio_bytes = 640
    ; flush_lateness_ms = 0.0
    ; started_ms = 0.0
    ; timeout_gen = 1
    }
  in
  conn.pending <- Some pending;
  Hashtbl.add s.conns conn.id conn;
  conn
;;

let prepare_receiving_slot s idx response =
  let peer, slot_fd = Unix.socketpair Unix.PF_UNIX Unix.SOCK_STREAM 0 in
  write_all peer response;
  close_quiet peer;
  let conn = create_closed_pending_conn s in
  let slot = s.slots.(idx) in
  slot.fd <- Some slot_fd;
  slot.owner <- Some conn.id;
  slot.state <- Types.Slot_receiving;
  slot.retried <- true;
  conn, slot
;;

let test_signal_handlers_ignore_sigpipe () =
  Sys.Safe.set_signal Sys.sigpipe Sys.Signal_default;
  Server.install_process_signal_handlers ();
  let previous = Sys.Safe.signal Sys.sigpipe Sys.Signal_ignore in
  Alcotest.(check bool)
    "SIGPIPE ignored"
    true
    (match previous with
     | Sys.Signal_ignore -> true
     | Sys.Signal_default | Sys.Signal_handle _ -> false)
;;

let test_idle_slot_event_closes_keepalive () =
  with_server 1 (fun s ->
    let slot = s.slots.(0) in
    let before = Int_stack.length s.free_slots in
    Server.handle_event s ~token:(Types.slot_token slot.idx) ~events:Epoll.epollhup;
    let peer, fd = Unix.socketpair Unix.PF_UNIX Unix.SOCK_STREAM 0 in
    close_quiet peer;
    slot.fd <- Some fd;
    Server.handle_event s ~token:(Types.slot_token slot.idx) ~events:Epoll.epollhup;
    Alcotest.(check int) "free stack unchanged" before (Int_stack.length s.free_slots);
    Alcotest.(check bool)
      "slot stays idle"
      true
      (match slot.state with
       | Types.Slot_idle -> true
       | Types.Slot_connecting | Types.Slot_sending | Types.Slot_receiving -> false);
    Alcotest.(check bool) "slot has no fd" true (Option.is_none slot.fd))
;;

let test_free_slot_is_idempotent_for_stale_events () =
  with_server 1 (fun s ->
    let idx = pop_free_slot s in
    let slot = s.slots.(idx) in
    slot.owner <- Some 123;
    slot.state <- Types.Slot_receiving;
    Http_slot.free_slot s slot;
    Http_slot.free_slot s slot;
    Alcotest.(check int)
      "free stack restored once"
      (Int_stack.capacity s.free_slots)
      (Int_stack.length s.free_slots))
;;

let test_readable_hup_drains_complete_inference_response () =
  with_server 1 (fun s ->
    let idx = pop_free_slot s in
    let body =
      {|{"rms":1.5,"zero_crossings":2,"checksum":3,"samples":1280,"transcript":"now","audio_bytes":640}|}
    in
    let response =
      Printf.sprintf
        "HTTP/1.1 200 OK\r\nContent-Length: %d\r\nConnection: close\r\n\r\n%s"
        (String.length body)
        body
    in
    let conn, slot = prepare_receiving_slot s idx response in
    Server.handle_event
      s
      ~token:(Types.slot_token slot.idx)
      ~events:(Epoll.epollin lor Epoll.epollhup);
    let output = Bytes.sub_string conn.output.out 0 conn.output.out_len in
    Alcotest.(check bool)
      "response delivered as partial"
      true
      (contains output {|"type":"partial"|});
    Alcotest.(check bool)
      "not delivered as error"
      false
      (contains output {|"type":"error"|});
    Alcotest.(check int)
      "free stack restored"
      (Int_stack.capacity s.free_slots)
      (Int_stack.length s.free_slots))
;;

let test_missing_content_length_response_closes_slot_and_errors () =
  with_server 1 (fun s ->
    let idx = pop_free_slot s in
    let response = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nignored-body" in
    let conn, slot = prepare_receiving_slot s idx response in
    Server.handle_event
      s
      ~token:(Types.slot_token slot.idx)
      ~events:(Epoll.epollin lor Epoll.epollhup);
    let output = Bytes.sub_string conn.output.out 0 conn.output.out_len in
    Alcotest.(check bool)
      "missing length delivered as error"
      true
      (contains output {|"type":"error"|});
    Alcotest.(check bool)
      "missing length is parse error"
      true
      (contains output {|"kind":"parse_error"|});
    Alcotest.(check bool) "slot fd closed" true (Option.is_none slot.fd);
    Alcotest.(check int)
      "free stack restored"
      (Int_stack.capacity s.free_slots)
      (Int_stack.length s.free_slots))
;;

let test_http_4xx_response_is_non_retryable_and_closes_slot () =
  with_server 1 (fun s ->
    let idx = pop_free_slot s in
    let response = "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n" in
    let conn, slot = prepare_receiving_slot s idx response in
    Server.handle_event s ~token:(Types.slot_token slot.idx) ~events:Epoll.epollin;
    let output = Bytes.sub_string conn.output.out 0 conn.output.out_len in
    Alcotest.(check bool)
      "4xx delivered as http_4xx"
      true
      (contains output {|"kind":"http_4xx"|});
    Alcotest.(check bool)
      "4xx is not retryable"
      true
      (contains output {|"retryable":false|});
    Alcotest.(check bool)
      "status is preserved"
      true
      (contains output {|"inference_status":400|});
    Alcotest.(check bool) "slot fd closed" true (Option.is_none slot.fd);
    Alcotest.(check int)
      "free stack restored"
      (Int_stack.capacity s.free_slots)
      (Int_stack.length s.free_slots))
;;

let mask = "\001\002\003\004"

let masked_frame byte0 payload =
  let len = String.length payload in
  let ext = if len < 126 then 0 else 2 in
  let b = Bytes.create (2 + ext + 4 + len) in
  Bytes.set b 0 (Char.chr byte0);
  if len < 126
  then Bytes.set b 1 (Char.chr (0x80 lor len))
  else (
    Bytes.set b 1 (Char.chr (0x80 lor 126));
    Bytes.set_uint16_be b 2 len);
  Bytes.blit_string mask 0 b (2 + ext) 4;
  String.iteri
    (fun i ch ->
      Bytes.set
        b
        (2 + ext + 4 + i)
        (Char.chr (Char.code ch lxor Char.code mask.[i land 3])))
    payload;
  Bytes.unsafe_to_string b
;;

let pcm_frame seq = String.init 640 (fun i -> Char.chr (((seq * 31) + i) land 0xff))
let start_frame = masked_frame 0x81 {|{"type":"start"}|}
let peers : (int, Unix.file_descr * Buffer.t) Hashtbl.t = Hashtbl.create 8

let with_open_conn ?(started = true) s f =
  let peer, fd = Unix.socketpair Unix.PF_UNIX Unix.SOCK_STREAM 0 in
  Unix.set_nonblock peer;
  let c = Conn_io.create_conn s fd in
  c.state <- Types.Open;
  c.started <- started;
  Hashtbl.add s.Types.conns c.id c;
  Hashtbl.replace peers c.id (peer, Buffer.create 256);
  c.events <- Conn_io.conn_events c;
  Epoll.add s.epoll fd ~events:c.events ~token:(Types.conn_token c.id);
  Fun.protect ~finally:(fun () -> close_quiet peer) (fun () -> f c)
;;

let drain fd =
  let buf = Bytes.create 4096 in
  let b = Buffer.create 256 in
  let rec loop () =
    match Unix.read fd buf 0 (Bytes.length buf) with
    | 0 -> ()
    | n ->
      Buffer.add_subbytes b buf 0 n;
      loop ()
    | exception Unix.Unix_error ((Unix.EAGAIN | Unix.EWOULDBLOCK), _, _) -> ()
  in
  loop ();
  Buffer.contents b
;;

let feed s (c : Types.conn) data =
  Dynbuf.append_string c.input data;
  Frames.process_frames s c
;;

let output (c : Types.conn) =
  let peer, received = Hashtbl.find peers c.id in
  Buffer.add_string received (drain peer);
  Buffer.contents received
  ^ Bytes.sub_string c.output.out c.output.out_pos (c.output.out_len - c.output.out_pos)
;;

let test_invalid_binary_sizes_close_1003 () =
  List.iter
    (fun size ->
      with_server 1 (fun s ->
        with_open_conn s (fun c ->
          feed s c (masked_frame 0x82 (String.make size 'a'));
          Alcotest.(check string)
            (Printf.sprintf "%d-byte frame closes 1003" size)
            (Ws.close ~code:1003 ())
            (output c);
          Alcotest.(check int) "no frame recorded" 0 c.seq;
          Alcotest.(check bool) "closing" true c.close_after_write)))
    [ 0; 10; 639; 641 ]
;;

let test_640_frames_split_across_reads_keep_order () =
  with_server 1 (fun s ->
    with_open_conn ~started:false s (fun c ->
      let f1 = masked_frame 0x82 (pcm_frame 1) in
      let f2 = masked_frame 0x82 (pcm_frame 2) in
      feed s c (start_frame ^ f1 ^ String.sub f2 0 300);
      Alcotest.(check bool) "started" true c.started;
      Alcotest.(check int) "first frame recorded" 1 c.seq;
      feed s c (String.sub f2 300 (String.length f2 - 300));
      Alcotest.(check int) "second frame recorded" 2 c.seq;
      Alcotest.(check int) "batch oldest" 1 c.batch_oldest_seq;
      Alcotest.(check int) "batch newest" 2 c.batch_newest_seq;
      Alcotest.(check string)
        "pcm is frames concatenated in seq order"
        (pcm_frame 1 ^ pcm_frame 2)
        (Bytes.sub_string c.pcm.data 0 c.pcm.len);
      Alcotest.(check string) "nothing written" "" (output c)))
;;

let test_fragmented_data_frames_close_1002 () =
  with_server 1 (fun s ->
    with_open_conn s (fun c ->
      feed s c (masked_frame 0x02 (pcm_frame 1));
      Alcotest.(check string)
        "non-FIN binary closes 1002"
        (Ws.close ~code:1002 ())
        (output c);
      Alcotest.(check int) "fragment not recorded as a frame" 0 c.seq));
  with_server 1 (fun s ->
    with_open_conn ~started:false s (fun c ->
      feed s c (masked_frame 0x01 {|{"type":"start"}|});
      Alcotest.(check string)
        "non-FIN start closes 1002"
        (Ws.close ~code:1002 ())
        (output c);
      Alcotest.(check bool) "not started" false c.started))
;;

let attach_inference_peer (s : Types.server) =
  let peer, fd = Unix.socketpair Unix.PF_UNIX Unix.SOCK_STREAM 0 in
  Unix.set_nonblock peer;
  Unix.set_nonblock fd;
  s.slots.(0).fd <- Some fd;
  peer
;;

let respond s peer =
  let body =
    {|{"rms":1.5,"zero_crossings":2,"checksum":3,"samples":1280,"transcript":"now","audio_bytes":640}|}
  in
  let wait fd = ignore (Unix.select [ fd ] [] [] 1.0 : _ * _ * _) in
  wait peer;
  let request = drain peer in
  write_all
    peer
    (Printf.sprintf
       "HTTP/1.1 200 OK\r\nContent-Length: %d\r\n\r\n%s"
       (String.length body)
       body);
  Option.iter wait s.Types.slots.(0).fd;
  Server.handle_event s ~token:(Types.slot_token 0) ~events:Epoll.epollin;
  request
;;

let flush_all s conns = List.iter (fun c -> Timers.flush_conn s c (Types.now_ms ())) conns
let frame seq = masked_frame 0x82 (pcm_frame seq)

let test_pool_exhaustion_queues_in_order () =
  with_server 1 (fun s ->
    let peer = attach_inference_peer s in
    with_open_conn s (fun c1 ->
      with_open_conn s (fun c2 ->
        with_open_conn s (fun c3 ->
          with_open_conn s (fun c4 ->
            List.iter (fun c -> feed s c (frame 1)) [ c1; c2; c3; c4 ];
            flush_all s [ c1; c2; c3; c4 ];
            Alcotest.(check int) "c1 holds the slot" 0 c1.slot;
            Alcotest.(check (list bool))
              "others queued"
              [ true; true; true ]
              (List.map (fun (c : Types.conn) -> c.queued) [ c2; c3; c4 ]);
            Alcotest.(check string) "no error frame" "" (output c2);
            feed s c2 (frame 2);
            Conn_io.close_conn s c3;
            ignore (respond s peer : string);
            Alcotest.(check bool)
              "c1 partial"
              true
              (contains (output c1) {|"type":"partial"|});
            Timers.process_timers s;
            Alcotest.(check int) "c2 served next" 0 c2.slot;
            Alcotest.(check int) "c2 batch taken" 0 c2.pcm.len;
            Alcotest.(check bool)
              "c2 request carries both frames"
              true
              (contains (respond s peer) "Content-Length: 1280\r\n");
            Alcotest.(check bool)
              "c2 partial covers 1..=2"
              true
              (contains
                 (output c2)
                 {|"oldest_frame_seq":1,"newest_frame_seq":2,"frames":2|});
            Timers.process_timers s;
            Alcotest.(check int) "closed c3 skipped, c4 served" 0 c4.slot)))))
;;

let test_timeout_while_queued_consumes_batch () =
  with_server 1 (fun s ->
    let peer = attach_inference_peer s in
    with_open_conn s (fun c1 ->
      with_open_conn s (fun c2 ->
        feed s c1 (frame 1);
        feed s c2 (frame 1);
        flush_all s [ c1; c2 ];
        feed s c2 (frame 2);
        let gen = (Option.get c2.pending).timeout_gen in
        Timers.timeout_conn s c2 (Types.now_ms ()) gen;
        let out = output c2 in
        Alcotest.(check bool) "timeout error" true (contains out {|"kind":"timeout"|});
        Alcotest.(check bool)
          "error covers 1..=2"
          true
          (contains out {|"oldest_frame_seq":1,"newest_frame_seq":2,"frames":2|});
        Alcotest.(check bool) "dequeued" false c2.queued;
        Alcotest.(check int) "pcm drained" 0 c2.pcm.len;
        ignore (respond s peer : string);
        Timers.process_timers s;
        Alcotest.(check int) "slot stays free" 1 (Int_stack.length s.free_slots);
        Alcotest.(check int) "c2 not served" (-1) c2.slot)))
;;

let with_inference_listener f =
  let listener = Unix.socket Unix.PF_INET Unix.SOCK_STREAM 0 in
  Fun.protect
    ~finally:(fun () -> close_quiet listener)
    (fun () ->
      Unix.bind listener (Unix.ADDR_INET (Unix.inet_addr_loopback, 0));
      Unix.listen listener 4;
      match Unix.getsockname listener with
      | Unix.ADDR_INET (_, port) -> f listener port
      | Unix.ADDR_UNIX _ -> Alcotest.fail "expected inet listener")
;;

let test_dead_keepalive_retries_once () =
  with_inference_listener (fun listener inference_port ->
    with_server ~inference_port 1 (fun s ->
      let peer = attach_inference_peer s in
      Unix.shutdown peer Unix.SHUTDOWN_SEND;
      with_open_conn s (fun c ->
        feed s c (frame 1);
        flush_all s [ c ];
        let token = Types.slot_token 0 in
        let all = Epoll.epollin lor Epoll.epollerr lor Epoll.epollhup in
        Server.handle_event s ~token ~events:all;
        Alcotest.(check bool) "reconnected once" true s.slots.(0).retried;
        Alcotest.(check bool)
          "no error yet"
          false
          (contains (output c) {|"type":"error"|});
        let upstream, _ = Unix.accept listener in
        Unix.set_nonblock upstream;
        Fun.protect
          ~finally:(fun () -> close_quiet upstream)
          (fun () ->
            Server.handle_event s ~token ~events:Epoll.epollout;
            Server.handle_event s ~token ~events:Epoll.epollout;
            ignore (respond s upstream : string);
            Alcotest.(check bool)
              "partial"
              true
              (contains (output c) {|"type":"partial"|});
            Alcotest.(check bool)
              "no error"
              false
              (contains (output c) {|"type":"error"|})))))
;;

let test_timeout_in_timer_pass_serves_waiter () =
  with_inference_listener (fun _listener inference_port ->
    with_server ~inference_port 1 (fun s ->
      ignore (attach_inference_peer s : Unix.file_descr);
      with_open_conn s (fun c1 ->
        with_open_conn s (fun c2 ->
          feed s c1 (frame 1);
          feed s c2 (frame 1);
          flush_all s [ c1; c2 ];
          let p = Option.get c1.pending in
          Types.schedule_timeout s c1 { p with started_ms = p.started_ms -. 3000.0 };
          Timers.process_timers s;
          Alcotest.(check bool)
            "c1 timed out"
            true
            (contains (output c1) {|"kind":"timeout"|});
          Alcotest.(check bool) "c2 dequeued" false c2.queued;
          Alcotest.(check int) "c2 holds the slot" 0 c2.slot))))
;;

let test_free_slot_survives_failed_register () =
  with_server 1 (fun s ->
    let idx = pop_free_slot s in
    let slot = s.slots.(idx) in
    let path = Filename.temp_file "slot" ".fd" in
    slot.fd <- Some (Unix.openfile path [ Unix.O_RDONLY ] 0);
    Sys.remove path;
    slot.owner <- Some 1;
    slot.state <- Types.Slot_receiving;
    Http_slot.free_slot s slot;
    Alcotest.(check bool) "fd closed" true (Option.is_none slot.fd);
    Alcotest.(check int) "slot freed" 1 (Int_stack.length s.free_slots))
;;

let test_no_data_frames_after_close () =
  with_server 1 (fun s ->
    with_open_conn s (fun c ->
      feed s c (masked_frame 0x82 (pcm_frame 1));
      let pending : Types.pending =
        { oldest_seq = 1
        ; newest_seq = 1
        ; oldest_ms = 0.0
        ; newest_ms = 0.0
        ; frames = 1
        ; audio_bytes = 640
        ; flush_lateness_ms = 0.0
        ; started_ms = 0.0
        ; timeout_gen = 1
        }
      in
      c.pending <- Some pending;
      Conn_io.enqueue_close s c 1000;
      Infer_pool.deliver_result
        s
        c.id
        (Ok
           { rms = 1.0
           ; zero_crossings = 1
           ; checksum = 1
           ; samples = 320
           ; transcript = "now"
           ; audio_bytes = 640
           });
      Alcotest.(check string) "only the close frame" (Ws.close ~code:1000 ()) (output c);
      let free = Int_stack.length s.free_slots in
      Timers.flush_conn s c (Types.now_ms ());
      Alcotest.(check int) "no inference submitted" free (Int_stack.length s.free_slots);
      Alcotest.(check string)
        "still only the close frame"
        (Ws.close ~code:1000 ())
        (output c)))
;;

let () =
  Alcotest.run
    "stt-ocaml-oxcaml-epoll-linux"
    [ ( "server"
      , [ Alcotest.test_case
            "signal handlers ignore SIGPIPE"
            `Quick
            test_signal_handlers_ignore_sigpipe
        ; Alcotest.test_case
            "idle slot event closes keep-alive"
            `Quick
            test_idle_slot_event_closes_keepalive
        ; Alcotest.test_case
            "free slot is idempotent for stale events"
            `Quick
            test_free_slot_is_idempotent_for_stale_events
        ; Alcotest.test_case
            "readable HUP drains complete inference response"
            `Quick
            test_readable_hup_drains_complete_inference_response
        ; Alcotest.test_case
            "missing content length response closes slot and errors"
            `Quick
            test_missing_content_length_response_closes_slot_and_errors
        ; Alcotest.test_case
            "HTTP 4xx response is non-retryable and closes slot"
            `Quick
            test_http_4xx_response_is_non_retryable_and_closes_slot
        ; Alcotest.test_case
            "invalid binary sizes close 1003"
            `Quick
            test_invalid_binary_sizes_close_1003
        ; Alcotest.test_case
            "640 frames split across reads keep order"
            `Quick
            test_640_frames_split_across_reads_keep_order
        ; Alcotest.test_case
            "fragmented data frames close 1002"
            `Quick
            test_fragmented_data_frames_close_1002
        ; Alcotest.test_case
            "pool exhaustion queues in order"
            `Quick
            test_pool_exhaustion_queues_in_order
        ; Alcotest.test_case
            "timeout while queued consumes batch"
            `Quick
            test_timeout_while_queued_consumes_batch
        ; Alcotest.test_case
            "dead keep-alive retries once"
            `Quick
            test_dead_keepalive_retries_once
        ; Alcotest.test_case
            "timeout in timer pass serves waiter"
            `Quick
            test_timeout_in_timer_pass_serves_waiter
        ; Alcotest.test_case
            "free slot survives failed register"
            `Quick
            test_free_slot_survives_failed_register
        ; Alcotest.test_case
            "no data frames after close"
            `Quick
            test_no_data_frames_after_close
        ] )
    ]
;;
