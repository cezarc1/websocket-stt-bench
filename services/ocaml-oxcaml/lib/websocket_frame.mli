type opcode =
  | Continuation
  | Text
  | Binary
  | Close
  | Ping
  | Pong
  | Other of int

type t =
  { fin : bool
  ; opcode : opcode
  ; payload : string
  }

type header =
  { mutable fin : bool
  ; mutable opcode : int
  ; mutable header_len : int
  ; mutable payload_len : int
  }

val create_header : unit -> header
val opcode_of_int : int -> opcode

val unmask_into
  :  Core.Bigstring.t
  -> pos:int
  -> len:int
  -> mask_pos:int
  -> Bytes.t
  -> dst_pos:int
  -> unit

val unmask_to_string : Core.Bigstring.t -> pos:int -> len:int -> mask_pos:int -> string
val pause_reading : int

val handle_chunk
  :  header
  -> on_frame:(Core.Bigstring.t -> pos:int -> int)
  -> reject_early:(unit -> int)
  -> wait:(unit -> unit Async.Deferred.t)
  -> Core.Bigstring.t
  -> pos:int
  -> len:int
  -> int Async.Reader.handle_chunk_result Async.Deferred.t

val write_frame : Async.Writer.t -> t -> unit
val write : Async.Writer.t -> t -> unit Async.Deferred.t
val text : string -> t
val binary : string -> t
val close : ?code:int -> unit -> t
val pong : string -> t
val valid_close_payload : string -> bool
