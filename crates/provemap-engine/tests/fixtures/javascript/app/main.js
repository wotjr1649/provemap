import { Circle, helper as h } from "./shapes.js";

function run() {
  const c = new Circle();
  c.area();
  h(1);
  c["area"]();
  console.log("ok");
}

const traced = () => {
  run();
};

run();
