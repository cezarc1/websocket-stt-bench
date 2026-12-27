open! Core

type t

val create : Config.t -> t

type conn

val create_conn : unit -> conn
val close_conn : conn -> unit Async.Deferred.t

type error =
  { stage : Protocol.Error_stage.t
  ; kind : Protocol.Error_kind.t
  ; message : string
  ; status : int option
  }

type outcome = { result : (Protocol.Infer_response.t, error) Result.t }

val request_timeout : Time_ns.Span.t
val send : t -> conn:conn -> body:Bytes.t -> body_len:int -> outcome Async.Deferred.t
