export type Foo = number;

export enum Color {
  Red,
}

export class Point {
  name = 1;
  get() {
    return 1;
  }
}

export function probe(y: any) {
  return y.get() + y.name;
}
