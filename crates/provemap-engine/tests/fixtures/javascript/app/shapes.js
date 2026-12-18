export class Shape {
  area() {
    return 0;
  }

  describe() {
    return helper(this.area());
  }
}

export class Circle extends Shape {
  constructor() {
    super();
  }

  area() {
    return areaOf(this);
  }
}

export function helper(x) {
  function inner(y) {
    return y;
  }
  return inner(x);
}

export const make = () => new Circle();
