// Sign only a complete, matching set of local desktop and mobile assets.
// Run after NSIS has added both setup executables to SHA256SUMS.txt.
import { readFileSync, writeFileSync } from 'node:fs'
import { basename, join, resolve } from 'node:path'
import { createHash, createPrivateKey, createPublicKey, sign, verify } from 'node:crypto'
import { fileURLToPath } from 'node:url'

const folder = resolve(process.argv[2])
const version = basename(folder)
if (!/^\d+\.\d+\.\d+$/.test(version)) throw Error('Expected out/<version>')
const key = createPrivateKey(readFileSync(process.env.PA_SIGNING_PATH))
const pub = createPublicKey(key)
const expected = readFileSync(fileURLToPath(new URL('./release-key.txt', import.meta.url)), 'utf8').trim()
if (pub.export({format:'jwk'}).x!==expected) throw Error('Release key mismatch')
const manifest=readFileSync(join(folder, 'SHA256SUMS.txt'))
const names=new Set()
for (const line of manifest.toString('utf8').trimEnd().split('\n')) {
  const match=/^([a-f0-9]{64})  ([A-Za-z0-9_.-]+)$/.exec(line)
  if (!match || names.has(match[2])) throw Error('Invalid manifest entry')
  const [,digest,file]=match
  if (!['THIRD-PARTY.txt','LICENSE'].includes(file) && !file.startsWith('personal-agent-'+version+'-')) throw Error('Unexpected release file')
  const actual=createHash('sha256').update(readFileSync(join(folder,file))).digest('hex')
  if(actual!==digest)throw Error(file+' changed')
  names.add(file)
}
for(const suffix of ['android.apk','windows-x64-setup.exe','windows-arm64-setup.exe','linux-x64.run','linux-arm64.run']){
  if (!names.has('personal-agent-'+version+'-'+suffix))throw Error('Missing '+suffix)
}
const message=Buffer.concat([Buffer.from('personal-agent-sums-v1\n'),manifest])
const signature=sign(null,message,key)
if(!verify(null,message,pub,signature))throw Error('Signature check failed')
writeFileSync(join(folder,'SHA256SUMS.sig'),signature.toString('base64url')+'\n')
console.log('Signed manifest for',version,names.size,'packages')
