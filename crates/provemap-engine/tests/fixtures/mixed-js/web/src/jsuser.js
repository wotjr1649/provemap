import { tsUtil } from "./util";
import { helper } from "./jslib.js";

export function useBoth() {
  helper();
  return new Widget() && tsUtil();
}
