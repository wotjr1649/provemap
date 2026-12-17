import { double, PI } from "./util";
import { User } from "./models/user";
import { double as twice } from "@app/util";
import missing from "./nowhere";
import * as util from "./util";

const user = new User("ada");
const total = double(PI) + twice(2) + util.double(1);

function run(n: number): string {
  const local = n + 1;
  legacy();
  return user.greet() + local + missing;
}

export { run, total };
export const unknown = user.nothing();
