open Types

let slot_is_free slot = slot.state = Slot_idle && slot.owner = None

let slot_can_handle_event slot =
  match slot.state, slot.owner with
  | Slot_idle, _ | _, None -> false
  | (Slot_connecting | Slot_sending | Slot_receiving), Some _ -> true
;;

let slot_has_readable_response_event slot events =
  slot.state = Slot_receiving && events land Epoll.epollin <> 0
;;

let has_socket_error_event events = events land (Epoll.epollerr lor Epoll.epollhup) <> 0

let slot_events = function
  | Slot_connecting | Slot_sending -> Epoll.epollout lor Epoll.epollerr lor Epoll.epollhup
  | Slot_receiving | Slot_idle -> Epoll.epollin lor Epoll.epollerr lor Epoll.epollhup
;;

let register_slot (s : server) (slot : slot) =
  match slot.fd with
  | None -> ()
  | Some fd ->
    let events = slot_events slot.state in
    if slot.registered = 0
    then Epoll.add s.epoll fd ~events ~token:(slot_token slot.idx)
    else if slot.registered <> events
    then Epoll.mod_ s.epoll fd ~events ~token:(slot_token slot.idx);
    slot.registered <- events
;;

let unregister_slot (s : server) (slot : slot) =
  match slot.fd with
  | None -> ()
  | Some fd ->
    if slot.registered <> 0
    then (
      epoll_del_quiet s fd;
      slot.registered <- 0)
;;

let close_slot_fd (s : server) (slot : slot) =
  unregister_slot s slot;
  match slot.fd with
  | None -> ()
  | Some fd ->
    close_fd_quiet fd;
    slot.fd <- None
;;

let free_slot (s : server) (slot : slot) =
  if slot_is_free slot
  then ()
  else (
    slot.owner <- None;
    slot.state <- Slot_idle;
    slot.req_pos <- 0;
    Dynbuf.clear slot.resp;
    (try register_slot s slot with
     | Unix.Unix_error _ -> close_slot_fd s slot);
    Int_stack.push s.free_slots slot.idx)
;;

let connect_slot (s : server) (slot : slot) =
  let fd = Unix.socket Unix.PF_INET Unix.SOCK_STREAM 0 in
  set_nonblock fd;
  slot.fd <- Some fd;
  slot.state <- Slot_connecting;
  (try Unix.connect fd s.inference_addr with
   | Unix.Unix_error ((Unix.EINPROGRESS | Unix.EALREADY | Unix.EWOULDBLOCK), _, _) -> ()
   | exn ->
     close_slot_fd s slot;
     raise exn);
  try register_slot s slot with
  | exn ->
    close_slot_fd s slot;
    raise exn
;;

let parse_http_response (b : Dynbuf.t) =
  match Http_response.parse b.data ~len:b.len with
  | None -> None
  | Some parsed ->
    Some (parsed.status, parsed.has_content_length, parsed.body_pos, parsed.body_len)
;;

let create_slot ~req_capacity idx =
  { idx
  ; fd = None
  ; registered = 0
  ; state = Slot_idle
  ; req = Dynbuf.create req_capacity
  ; req_pos = 0
  ; resp = Dynbuf.create 1024
  ; resp_scratch = Bytes.create 4096
  ; owner = None
  ; started_ms = 0.0
  ; retried = false
  }
;;
