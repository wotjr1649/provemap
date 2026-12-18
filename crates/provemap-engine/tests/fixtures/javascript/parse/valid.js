class Box {
  open() {
    return 1;
  }
}

class Maker {
  make() {
    return new Box().open();
  }
}
