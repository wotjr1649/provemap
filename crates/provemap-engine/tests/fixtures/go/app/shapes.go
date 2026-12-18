package app

const MaxSides = 12

type Shape interface {
	Area()
}

type Circle struct {
	R Radius
}

type Square struct{}

type Label Radius

func (c *Circle) Area() {
	areaOf(c)
}

func (s Square) Area() {}

func (c Circle) Describe() {
	helper(c.Area())
}

func helper() {}
