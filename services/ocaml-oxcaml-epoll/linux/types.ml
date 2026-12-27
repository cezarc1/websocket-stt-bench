module P = Stt_ocaml_oxcaml_epoll.Protocol
module Json_codec = Stt_ocaml_oxcaml_epoll.Json_codec
module Ws = Stt_ocaml_oxcaml_epoll.Ws
module Dynbuf = Stt_ocaml_oxcaml_epoll.Dynbuf
module Outbuf = Stt_ocaml_oxcaml_epoll.Outbuf
module Http_request = Stt_ocaml_oxcaml_epoll.Http_request
module Http_response = Stt_ocaml_oxcaml_epoll.Http_response
module Http_inbound = Stt_ocaml_oxcaml_epoll.Http_inbound
module Int_stack = Stt_ocaml_oxcaml_epoll.Int_stack
module Mask = Stt_ocaml_oxcaml_epoll.Mask
module Timer_heap = Stt_ocaml_oxcaml_epoll.Timer_heap

let listener_token = 1
let first_slot_token = 2
let first_conn_token = 10000
let request_timeout_ms = 2000.0
let now_ms () = Unix.gettimeofday () *. 1000.0

type conn_state =
  | Handshake
  | Open

type pending =
  { oldest_seq : int
  ; newest_seq : int
  ; oldest_ms : float
  ; newest_ms : float
  ; frames : int
  ; audio_bytes : int
  ; flush_lateness_ms : float
  ; started_ms : float
  ; timeout_gen : int
  }

type conn =
  { id : int
  ; fd : Unix.file_descr
  ; input : Dynbuf.t
  ; read_scratch : Bytes.t
  ; output : Outbuf.t
  ; writer : Json_codec.json_writer
  ; pcm : Dynbuf.t
  ; mutable batch_oldest_seq : int
  ; mutable batch_newest_seq : int
  ; mutable batch_oldest_ms : float
  ; mutable batch_newest_ms : float
  ; mutable batch_frames : int
  ; mutable seq : int
  ; mutable state : conn_state
  ; mutable started : bool
  ; mutable next_flush_ms : float
  ; mutable flush_gen : int
  ; mutable pending : pending option
  ; mutable slot : int
  ; mutable queued : bool
  ; mutable events : int
  ; mutable timeout_gen : int
  ; mutable close_after_write : bool
  ; mutable closed : bool
  }

type slot_state =
  | Slot_idle
  | Slot_connecting
  | Slot_sending
  | Slot_receiving

type slot =
  { idx : int
  ; mutable fd : Unix.file_descr option
  ; mutable registered : int
  ; mutable state : slot_state
  ; req : Dynbuf.t
  ; mutable req_pos : int
  ; resp : Dynbuf.t
  ; resp_scratch : Bytes.t
  ; mutable owner : int option
  ; mutable started_ms : float
  ; mutable retried : bool
  }

type server =
  { config : Config.t
  ; epoll : Epoll.t
  ; listener : Unix.file_descr
  ; inference_addr : Unix.sockaddr
  ; conns : (int, conn) Hashtbl.t
  ; slots : slot array
  ; free_slots : Int_stack.t
  ; waiting : (int * int) Queue.t
  ; timers : Timer_heap.t
  ; timer_event : Timer_heap.event
  ; mutable next_conn_id : int
  }

let conn_token id = first_conn_token + id
let token_conn token = token - first_conn_token
let slot_token idx = first_slot_token + idx
let token_slot token = token - first_slot_token
let timer_flush = 0
let timer_timeout = 1
let clear_batch (c : conn) = c.batch_frames <- 0

let schedule_flush (s : server) (c : conn) =
  Timer_heap.push
    s.timers
    ~at_ms:c.next_flush_ms
    ~token:c.id
    ~kind:timer_flush
    ~gen:c.flush_gen
;;

let schedule_timeout (s : server) (c : conn) (p : pending) =
  Timer_heap.push
    s.timers
    ~at_ms:(p.started_ms +. request_timeout_ms)
    ~token:c.id
    ~kind:timer_timeout
    ~gen:p.timeout_gen
;;

let set_nonblock fd =
  Unix.set_nonblock fd;
  try Unix.setsockopt fd Unix.TCP_NODELAY true with
  | Unix.Unix_error _ -> ()
;;

let epoll_del_quiet s fd =
  try Epoll.del s.epoll fd with
  | Unix.Unix_error _ -> ()
;;

let close_fd_quiet fd =
  try Unix.close fd with
  | Unix.Unix_error _ -> ()
;;
