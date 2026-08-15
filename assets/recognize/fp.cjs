const path = require('path')
const { Encode } = require(path.join(__dirname, 'sandbox.bundle.cjs'))
const fs = require('fs')

async function main() {
  const file = process.argv[2]
  const from = +(process.argv[3] || 4)
  const len = +(process.argv[4] || 6)
  const bytes = fs.readFileSync(file)
  const samples = new Float32Array(bytes.buffer, bytes.byteOffset, bytes.byteLength / 4)
  const audioLike = {
    sampleRate: 48000,
    numberOfChannels: 1,
    getChannelData: () => samples,
  }
  const fp = await Encode(audioLike, from, len, 0)
  console.log('FP_START')
  process.stdout.write(fp)
  console.log('\nFP_END')
}

main().catch((e) => {
  console.error('FP_ERR', e)
  process.exit(1)
})
