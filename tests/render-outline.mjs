// The 3D board slab follows the outline, cutouts and holes: `node tests/render-outline.mjs`.
import {triangulateLoops, buildSoup} from '../crates/copper-editor/assets/render/model3d.js';

const area = t => Math.abs((t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1])) / 2;
const total = region => region.triangles.reduce((sum, t) => sum + area(t), 0);
const circle = (cx, cy, r, n = 48) =>
  Array.from({length: n + 1}, (_, i) => [cx + r * Math.cos((i * 2 * Math.PI) / n), cy + r * Math.sin((i * 2 * Math.PI) / n)]);
// The area of the regular polygon a sampled circle is.
const sampled = (r, n = 48) => (n * r * r * Math.sin((2 * Math.PI) / n)) / 2;
const square = [[0, 0], [40, 0], [40, 30], [0, 30], [0, 0]];

const cases = {
  'a rectangle': [[square], 1200],
  'a rectangle with a hole': [[square, circle(3, 3, 1.1)], 1200 - sampled(1.1)],
  'a rectangle with a cutout and two holes': [
    [square, [[27, 18], [33, 18], [33, 23], [27, 23]], circle(3, 3, 1.1), circle(36, 5, 1.5)],
    1200 - 30 - sampled(1.1) - sampled(1.5),
  ],
  'an L shape': [[[[0, 0], [40, 0], [40, 10], [10, 10], [10, 30], [0, 30]]], 600],
  'a round board with a hole': [[circle(20, 20, 20, 96), circle(20, 20, 3)], sampled(20, 96) - sampled(3)],
  'a clockwise outline': [[[...square].reverse()], 1200],
};

let failed = 0;
for (const [name, [loops, expected]] of Object.entries(cases)) {
  const region = triangulateLoops(loops);
  const got = region ? total(region) : NaN;
  const ok = Math.abs(got - expected) < 1e-6;
  if (!ok) failed++;
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${name}: area ${got.toFixed(4)}, expected ${expected.toFixed(4)}`);
}

// Without loops the slab stays the bounding rectangle: two faces and four walls, 12 triangles.
const plain = buildSoup({board: {bounds_mm: [0, 0, 40, 30]}, components: []}, new Map(), 1.6);
const shaped = buildSoup(
  {board: {bounds_mm: [0, 0, 40, 30], outline_loops: [square, circle(3, 3, 1.1)]}, components: []},
  new Map(),
  1.6,
);
const rectangle = plain.positions.length / 3 === 36;
const holed = shaped.positions.length > plain.positions.length;
console.log(`${rectangle ? 'ok  ' : 'FAIL'} a scene without loops draws the bounding rectangle`);
console.log(`${holed ? 'ok  ' : 'FAIL'} a scene with loops draws its outline and hole walls`);
process.exit(failed || !rectangle || !holed ? 1 : 0);
