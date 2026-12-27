open! Core

type t

val create : ?diagnostics:Diagnostics.t -> Config.t -> t

type conn

val create_conn : unit -> conn
val close_conn : conn -> unit Async.Deferred.t

type error =
  { stage : Protocol.Error_stage.t
  ; kind : Protocol.Error_kind.t
  ; message : string
  ; status : int option
  }

type outcome =
  { result : (Protocol.Infer_response.t, error) Result.t
  ; token : Inflight_capability.Token.t
  }

val request_timeout : Time_ns.Span.t

val send
  :  ?trace_tid:int
  -> t
  -> conn:conn
  -> capability:Inflight_capability.t
  -> body:Bytes.t
  -> body_len:int
  -> outcome Async.Deferred.t
