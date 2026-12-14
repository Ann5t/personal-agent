// Keep the browser's supported wire protocol in lockstep with the Rust constant.
// Exits non-zero on drift so Windows/Linux CI fails before building a mismatched UI.
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { dirname, resolve } from 'node:path'
const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const rust = readFileSync(resolve(root, 'crates/protocol/src/lib.rs'), 'utf8')
const ts = readFileSync(resolve(root, 'apps/client/src/schema.ts'), 'utf8')
const r = rust.match(/pub const PROTOCOL: u32 = (\d+);/)
const t = ts.match(/export const PROTOCOL = (\d+)/)
if (!r || !t) { console.error('Cannot find PROTOCOL constant in Rust or TypeScript'); process.exit(1) }
if (r[1] !== t[1]) { console.error(`Protocol drift: Rust=${r[1]} TypeScript=${t[1]}`); process.exit(1) }
console.log(`OK: Rust and TypeScript protocol version agree (${r[1]})`)