open! Core
open! Async

let main () =
  Stt_ocaml_oxcaml.Runtime.assert_oxcaml ();
  let config = Stt_ocaml_oxcaml.Config.from_env () in
  Stt_ocaml_oxcaml.Server.start config
;;

let () =
  don't_wait_for (main ());
  never_returns (Scheduler.go ())
;;
