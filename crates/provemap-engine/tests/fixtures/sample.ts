import { readFile } from "node:fs/promises";

export interface Shape {
  area(): number;
}

export class Square implements Shape {
  constructor(private readonly side: number) {}

  area(): number {
    return this.side * this.side;
  }
}

export async function load(path: string): Promise<string> {
  return readFile(path, "utf8");
}
