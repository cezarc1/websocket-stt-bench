(* The first frame must be a start message (else close 1002); binary frames must be 640
   bytes (else close 1003). *)

val run
  :  config:Config.t
  -> inference:Inference.t
  -> reader:Async.Reader.t
  -> writer:Async.Writer.t
  -> unit Async.Deferred.t
