import { helper, Widget } from "./jslib.js";
import { Widget as W2 } from "./jslib";
import { View } from "./view.jsx";
import { m } from "./mod.mjs";
import legacy from "./legacy.cjs";
import { late } from "./late.mjs";
import { tsHelper } from "aliased";
import { tsUtil } from "aliased2";
import { fromMod } from "./mod";

export function run(): number {
  helper();
  new Widget();
  new W2();
  View;
  m;
  legacy;
  late;
  fromMod();
  return tsHelper() + tsUtil();
}
