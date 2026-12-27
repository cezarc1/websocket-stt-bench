open Types
open Conn_io
open Frames
open Http_slot
open Infer_pool
open Timers

let install_process_signal_handlers () = Sys.Safe.set_signal Sys.sigpipe Sys.Signal_ignore

let accept_loop s =
  let rec loop () =
    match Unix.accept s.listener with
    | fd, _addr ->
      set_nonblock fd;
      let c = create_conn s fd in
      Hashtbl.add s.conns c.id c;
      c.events <- conn_events c;
      Epoll.add s.epoll fd ~events:c.events ~token:(conn_token c.id);
      schedule_flush s c;
      loop ()
    | exception Unix.Unix_error ((Unix.EAGAIN | Unix.EWOULDBLOCK), _, _) -> ()
    | exception Unix.Unix_error (Unix.EINTR, _, _) -> loop ()
    | exception Unix.Unix_error _ -> ()
  in
  loop ()
;;

let bind_listener port =
  let fd = Unix.socket Unix.PF_INET Unix.SOCK_STREAM 0 in
  Unix.setsockopt fd Unix.SO_REUSEADDR true;
  set_nonblock fd;
  Unix.bind fd (Unix.ADDR_INET (Unix.inet_addr_any, port));
  Unix.listen fd 8192;
  fd
;;

let resolve_inference config =
  let entry = Unix.gethostbyname config.Config.inference_host in
  if Array.length entry.Unix.h_addr_list = 0
  then failwith ("cannot resolve " ^ config.inference_host)
  else Unix.ADDR_INET (entry.Unix.h_addr_list.(0), config.inference_port)
;;

let create_server config =
  let epoll = Epoll.create 0 in
  let listener = bind_listener config.Config.port in
  Epoll.add epoll listener ~events:Epoll.epollin ~token:listener_token;
  let slots =
    Array.init
      config.inference_http_clients
      (create_slot ~req_capacity:(64 * P.frame_bytes))
  in
  { config
  ; epoll
  ; listener
  ; inference_addr = resolve_inference config
  ; conns = Hashtbl.create 4096
  ; slots
  ; free_slots = Int_stack.of_init config.inference_http_clients Fun.id
  ; waiting = Queue.create ()
  ; timers = Timer_heap.create 1024
  ; timer_event = Timer_heap.create_event ()
  ; next_conn_id = 1
  }
;;

let handle_event s ~token ~events =
  if token = listener_token
  then accept_loop s
  else if token >= first_slot_token && token < first_slot_token + Array.length s.slots
  then (
    let slot = s.slots.(token_slot token) in
    if slot_is_free slot
    then close_slot_fd s slot
    else if slot_can_handle_event slot
    then
      if slot_has_readable_response_event slot events
      then drive_slot s slot
      else if has_socket_error_event events
      then retry_or_fail s slot "inference socket error"
      else drive_slot s slot)
  else if token >= first_conn_token
  then (
    match Hashtbl.find_opt s.conns (token_conn token) with
    | None -> ()
    | Some c ->
      if events land (Epoll.epollerr lor Epoll.epollhup) <> 0
      then close_conn s c
      else (
        if events land Epoll.epollin <> 0 then read_conn s c;
        if (not c.closed) && events land Epoll.epollout <> 0 then write_conn s c))
;;

let run config =
  let s = create_server config in
  let ready = Array.make (4096 * 2) 0 in
  Printf.eprintf
    "{\"runtime\":\"ocaml-oxcaml-epoll\",\"port\":%d,\"inference\":\"%s:%d\",\"inference_clients\":%d,\"flush_interval_ms\":%d}\n\
     %!"
    config.Config.port
    config.inference_host
    config.inference_port
    config.inference_http_clients
    config.flush_interval_ms;
  while true do
    process_timers s;
    Epoll.iter_ready_into
      s.epoll
      ~ready
      ~maxevents:4096
      ~timeout_ms:(next_timeout_ms s)
      ~f:(handle_event s);
    process_timers s
  done
;;
