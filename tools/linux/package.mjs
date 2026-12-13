// Produces a single self-extracting Linux installer. The release key is local
// to the publisher. No signing key is copied to the repository or the package.
import { createHash, createPrivateKey, createPublicKey, sign } from 'node:crypto'
import { readFileSync, writeFileSync } from 'node:fs'
import { basename, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const dir = process.argv[2]
const version = basename(dir)
if (!/^\d+\.\d+\.\d+$/.test(version)) throw Error('Expected out/<version>')
const key = createPrivateKey(readFileSync(process.env.PA_SIGNING_PATH))
const pub = createPublicKey(key).export({ format: 'jwk' }).x
const expected = readFileSync(fileURLToPath(new URL('../release-key.txt', import.meta.url)), 'utf8').trim()
if (pub !== expected) throw Error('Release key mismatch')
const hash = (bytes) => createHash('sha256').update(bytes).digest('hex')

for (const arch of ['x64','arm64']) {
    const name = join(dir, 'personal-agent-' + version + '-linux-' + arch)
    const data = readFileSync(name + '.tar.gz')
    const setup = [
        'set -eu',
        'umask 077',
        'case "$0" in /*) file=$0 ;; *) file=$PWD/$0 ;; esac',
        'dir=$(mktemp -d "$HOME/.personal-agent-setup.XXXXXXXX")',
        "cleanup() { rm -f -- " + ['package','CONTENTS.sha256','install.sh','personal-agent','mark.svg','THIRD-PARTY.txt'].map(n => '"$dir/'+n+'"').join(' ') + ' ; rmdir -- "$dir" 2>/dev/null || true; }',
        'trap cleanup EXIT',
        "trap 'exit 1' INT TERM HUP",
        'tail -c ' + data.length + ' "$file" > "$dir/package"',
        'if [ "$(sha256sum < "$dir/package" | cut -d" " -f1)" != "' + hash(data) + '" ]; then echo "安装文件不完整，请重新下载。" >&2; exit 1; fi',
        'tar -xzf "$dir/package" -C "$dir"',
        'if [ "$#" = 0 ]; then set -- --choose; fi',
        '/bin/sh "$dir/install.sh" "$@"',
        'exit 0',
        ''
    ].join('\n')
    const content = Buffer.concat([Buffer.from(setup), data])
    const signed = Buffer.from(['personal-agent-linux-v1', version, arch, createHash('sha256').update(content).digest('base64url')].join('\n'))
    const signature = sign(null, signed, key).toString('base64url')
    const header = Buffer.from('#!/bin/sh\n# PA1 '+version+' '+arch+' '+signature+'\n')
    writeFileSync(name + '.run', Buffer.concat([header,content]), { mode: 0o755 })
    console.log(basename(name) + '.run')
}
