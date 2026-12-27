// The colour fields' maths: hex with alpha (which a native colour input drops), the
// picker's hue/saturation/value. No browser needed.

import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { hsvToRgb, parseHex, rgbToHsv, toHex } from "../src/color.ts";

const close = (a, b, eps = 1e-9) => Math.abs(a - b) < eps;

describe("colour fields", () => {
  it("read every hex form the model takes, and keep alpha", () => {
    assert.deepEqual(parseHex("#ff4f00"), { r: 255, g: 79, b: 0, a: 255 });
    assert.deepEqual(parseHex("#ff4f00cc"), { r: 255, g: 79, b: 0, a: 204 });
    assert.deepEqual(parseHex("#abc"), { r: 170, g: 187, b: 204, a: 255 });
    assert.deepEqual(parseHex("abcd"), { r: 170, g: 187, b: 204, a: 221 });
    for (const bad of ["", "#ff4f0", "#gg0000", "red"]) assert.equal(parseHex(bad), null, bad);
    assert.equal(toHex({ r: 255, g: 79, b: 0, a: 255 }), "#ff4f00");
    assert.equal(toHex({ r: 255, g: 79, b: 0, a: 204 }), "#ff4f00cc");
  });

  it("go round hue, saturation and value without drifting", () => {
    for (const hex of ["#ff4f00", "#3b82f6", "#808080", "#000000", "#ffffff", "#a08060"]) {
      const c = parseHex(hex);
      assert.equal(toHex(hsvToRgb(rgbToHsv(c))), hex);
    }
    assert.deepEqual(rgbToHsv(parseHex("#ff0000")), { h: 0, s: 1, v: 1 });
    assert.ok(close(rgbToHsv(parseHex("#00ff00")).h, 120) && close(rgbToHsv(parseHex("#0000ff")).h, 240));
  });
});
