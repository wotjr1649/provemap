package p;

class Box {
    int open() {
        return 1;
    }
}

class Maker {
    int make() {
        return new Box().open();
    }
}
