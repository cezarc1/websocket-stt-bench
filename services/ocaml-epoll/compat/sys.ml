(* Stock-OCaml stand-in for the one OxCaml-stdlib API the shared epoll source uses.

   The ocaml-epoll gateway has no source of its own: docker/ocaml-epoll.Dockerfile builds
   services/ocaml-oxcaml-epoll unchanged and copies this file next to the modules that
   call [Sys.Safe.*] (linux/ and test/), where it shadows [Stdlib.Sys]. OxCaml's
   [Sys.Safe.signal] is the same [caml_install_signal_handler] primitive as upstream
   [Sys.signal]; it differs only in the [@ portable] mode on the handler, which stock
   OCaml does not have. This file is never part of the OxCaml build. *)
include Stdlib.Sys

module Safe = struct
  let signal = Stdlib.Sys.signal
  let set_signal = Stdlib.Sys.set_signal
end
