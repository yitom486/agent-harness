import { execFileSync } from 'node:child_process'
import { readFileSync, writeFileSync, copyFileSync, mkdirSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
process.chdir(fileURLToPath(new URL('../../',import.meta.url)))
const run = (cmd,...args) => execFileSync(cmd,args,{stdio:'inherit'})
const out = 'target/controls/'
mkdirSync(out,{recursive:true})
run('cargo','build','-p','turnforge-controls','--locked','--target','wasm32-unknown-unknown','--release')
run('wasm-bindgen','--target','nodejs','--out-dir',out,'target/wasm32-unknown-unknown/release/turnforge_controls.wasm')
const glue = readFileSync(out+'turnforge_controls.js','utf8')
const bytes = readFileSync(out+'turnforge_controls_bg.wasm').toString('base64')
const start = glue.indexOf('const wasmPath =')
const end = glue.indexOf('const wasmModule =')
if(start < 0 || end <= start) throw Error('unexpected wasm-bindgen loader')
writeFileSync(out+'index.cjs',glue.slice(0,start)+"const wasmBytes = Buffer.from('"+bytes+"','base64')\n"+glue.slice(end)+"\nmodule.exports = require('./controls.cjs')(prepare)\n")
for(const file of ['controls.cjs','controls.d.ts']) copyFileSync('bindings/node/'+file,out+file)
for(const file of ['package.json','README.md']) copyFileSync('bindings/controls/'+file,out+file)
