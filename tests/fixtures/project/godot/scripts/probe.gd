# Not used by any scene. The language-server probe opens it: the misspelt
# variable in print() is a deliberate error, and `greet` is defined in
# greeter.gd.
extends Node


func _ready() -> void:
	var greeter := Greeter.new()
	var total := 0
	print(greeter.greet("probe"), totl)
