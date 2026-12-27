type t

module Token : sig
  type t
end

val create_for_session : unit -> t
val consume : t -> Token.t
val of_token : Token.t -> t
