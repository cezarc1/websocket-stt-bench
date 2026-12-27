open! Core
open! Async

type conn =
  { mutable rw : (Reader.t * Writer.t) option
  ; mutable epoch : int
  }

val create_conn : unit -> conn
val close_rw : Reader.t * Writer.t -> unit Async.Deferred.t
val close_conn : conn -> unit Async.Deferred.t
val dial : Tcp.Where_to_connect.inet -> (Reader.t * Writer.t) Async.Deferred.t

val write_request
  :  Writer.t
  -> header_prefix:string
  -> body:Bytes.t
  -> body_len:int
  -> unit Async.Deferred.t

val read_response_head
  :  Reader.t
  -> [ `Closed
     | `Bad_status of string
     | `Chunked_unsupported
     | `No_length
     | `Ok of int * int
     ]
       Async.Deferred.t

val read_exact : Reader.t -> len:int -> string option Async.Deferred.t
