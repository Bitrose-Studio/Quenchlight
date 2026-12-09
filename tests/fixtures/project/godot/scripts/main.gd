extends Node


func _ready() -> void:
	var greeter := Greeter.new()
	print(greeter.greet("Quenchlight"))
	get_tree().quit()
