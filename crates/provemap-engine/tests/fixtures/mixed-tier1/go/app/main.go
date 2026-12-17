package main

import "example.com/app"

func run() {
	c := app.NewCircle()
	c.Area()
	app.Helper()
	fmt.Println("ok")
}

func traced() {
	run()
}

func main() {
	run()
	(run)()
	f()()
}
