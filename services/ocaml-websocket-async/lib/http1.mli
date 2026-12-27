open! Core
open! Async

val read_headers : Reader.t -> [ `Ok of (string * string) list | `Eof ] Async.Deferred.t
val find : (string * string) list -> string -> string option

type request =
  { meth : string
  ; path : string
  ; version : string
  ; headers : (string * string) list
  }

(* A peer that closes mid-headers yields a request with empty headers; callers reject it. *)
val read_request : Reader.t -> request option Async.Deferred.t
