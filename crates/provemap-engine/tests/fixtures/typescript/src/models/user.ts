export interface Named {
  name: string;
}

export class User implements Named {
  constructor(public name: string) {}

  greet(): string {
    return "hi " + this.name;
  }

  whisper(): string {
    return this.absent;
  }

  shout(): string {
    return this.greet().toUpperCase();
  }
}
