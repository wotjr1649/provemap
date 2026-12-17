package p

type Box struct{}

func (b Box) Open() {}

func Make() {
	Box{}.Open()
}
