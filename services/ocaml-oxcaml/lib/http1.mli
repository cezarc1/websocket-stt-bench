open! Core
open! Async

val read_headers : Reader.t -> [ `Ok of (string * string) list | `Eof ] Async.Deferred.t
val find : (string * string) list -> string -> string option

type request =
  { meth : string
  ; path : string
  ; headers : (string * string) list
  }

val read_request : Reader.t -> request option Async.Deferred.t
