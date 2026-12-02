#!/usr/bin/env bash
# Fetch third-party NES test ROMs into the gitignored testdata/ folder.
# Nothing here runs during `cargo test`; the runners in
# crates/nes-core/tests/ skip when the data is missing. Most files come
# from christopherpow/nes-test-roms, pinned to one commit so CI caches
# stay stable (AccuracyCoin comes from its own repository, also
# pinned). See README "NES CPU: nestest" and "Audio (APU)".
#
# Usage: scripts/fetch-nes-testdata.sh [TARGET...]
#   nestest   kevtris' nestest.nes and Nintendulator's golden log
#             (8991 lines) into testdata/nestest/.
#   apu_test  blargg's `apu_test` single ROMs (8 files, about 200 KB)
#             into testdata/apu_test/.
#   mmc3      blargg's `mmc3_test_2` single ROMs (6 files) into
#             testdata/mmc3_test_2/.
#   cpu_interrupts
#             blargg's `cpu_interrupts_v2` single ROMs (5 files) into
#             testdata/cpu_interrupts_v2/.
#   ppu_vbl_nmi
#             blargg's `ppu_vbl_nmi` single ROMs (10 files) into
#             testdata/ppu_vbl_nmi/.
#   dmc_dma   blargg's `dmc_dma_during_read4` (5 files) and
#             `sprdma_and_dmc_dma` (2 files) into
#             testdata/dmc_dma_during_read4/ and
#             testdata/sprdma_and_dmc_dma/.
#   sprite_hit
#             blargg's `sprite_hit_tests_2005.10.05` (11 files) into
#             testdata/sprite_hit_tests/.
#   sprite_overflow
#             blargg's `sprite_overflow_tests` (5 files) into
#             testdata/sprite_overflow_tests/.
#   ppu_open_bus
#             blargg's `ppu_open_bus.nes` into testdata/ppu_open_bus/.
#   accuracycoin
#             100thCoin's AccuracyCoin.nes (MIT, from
#             github.com/100thCoin/AccuracyCoin) into
#             testdata/accuracycoin/.
#   ppu_timing
#             the PPU timing and PPU-register audit ROMs (32 files):
#             blargg's `vbl_nmi_timing`, `blargg_ppu_tests_2005.09.15b`,
#             `ppu_read_buffer`, `oam_read`, `oam_stress`,
#             `cpu_dummy_writes`, `cpu_dummy_reads`, `cpu_exec_space`
#             (PPU I/O), the older `mmc3_test` and `mmc3_irq_tests`,
#             each into testdata/<suite>/.
# With no arguments, fetches all eleven. Existing files are kept. The
# files of the last eight targets are checked against SHA-256 sums.
set -euo pipefail
cd "$(dirname "$0")/.."

rev=95d8f621ae55cee0d09b91519a8989ae0e64753b
url=https://raw.githubusercontent.com/christopherpow/nes-test-roms/$rev
accuracycoin_rev=fa5e13463e497626cc3c460662f9d56a08d75603
accuracycoin_url=https://raw.githubusercontent.com/100thCoin/AccuracyCoin/$accuracycoin_rev

# fetch_all DIR URL FILE...: downloads URL/FILE to DIR/FILE, skipping
# existing files.
fetch_all() {
  local dir=$1 base=$2
  shift 2
  mkdir -p "$dir"
  local args=()
  for file in "$@"; do
    [ -s "$dir/$file" ] && continue
    args+=(-o "$dir/$file" "$base/$file")
  done
  if [ "${#args[@]}" -gt 0 ]; then
    curl -fsSL --retry 3 --retry-delay 2 --remove-on-error \
      --parallel --parallel-max 8 "${args[@]}"
  fi
  echo "$(basename "$dir"): $(find "$dir" -type f | wc -l) files in $dir"
}

# fetch_checked DIR URL SUMS: like fetch_all, for the files listed in
# SUMS (`sha256sum` format), then checks them.
fetch_checked() {
  local dir=$1 base=$2 sums=$3
  # shellcheck disable=SC2046
  fetch_all "$dir" "$base" $(awk '{print $2}' <<<"$sums")
  (cd "$dir" && sha256sum -c --quiet <<<"$sums")
}

[ "$#" -eq 0 ] && set -- nestest apu_test mmc3 cpu_interrupts ppu_vbl_nmi \
  dmc_dma sprite_hit sprite_overflow ppu_open_bus accuracycoin ppu_timing
for arg in "$@"; do
  case $arg in
    nestest)
      fetch_all testdata/nestest "$url/other" nestest.nes nestest.log
      ;;
    apu_test)
      fetch_all testdata/apu_test "$url/apu_test/rom_singles" \
        1-len_ctr.nes 2-len_table.nes 3-irq_flag.nes 4-jitter.nes \
        5-len_timing.nes 6-irq_flag_timing.nes 7-dmc_basics.nes \
        8-dmc_rates.nes
      ;;
    mmc3)
      fetch_all testdata/mmc3_test_2 "$url/mmc3_test_2/rom_singles" \
        1-clocking.nes 2-details.nes 3-A12_clocking.nes \
        4-scanline_timing.nes 5-MMC3.nes 6-MMC3_alt.nes
      ;;
    cpu_interrupts)
      fetch_checked testdata/cpu_interrupts_v2 \
        "$url/cpu_interrupts_v2/rom_singles" "\
e402d36118f77dcbbe8ddca90c15fc76a46bcb30b25cb028c383e4a621de5fc0  1-cli_latency.nes
6e6bf6205930afcfebdc213c583df53986a688a8b36f8856b805ef4c1853e6eb  2-nmi_and_brk.nes
3008a9524d174a8aca562ff0361eba81da53e38cf1ebb5125322fe151f14d945  3-nmi_and_irq.nes
6d7b4c1947ada64679af56cf0c227286b2408afe1747dfaa4dc7363d57ff87f6  4-irq_and_dma.nes
f9e10b4a24d8f3cd3e51fb7457c72858aab96a6467fdbbd806d0661c2d32fdc7  5-branch_delays_irq.nes"
      ;;
    ppu_vbl_nmi)
      fetch_checked testdata/ppu_vbl_nmi "$url/ppu_vbl_nmi/rom_singles" "\
06aea5af4edab4e3141c939cd5ac9936f8758203b25dcaf84ae1a09db49e024a  01-vbl_basics.nes
dd98856130078844e3aa4bd95a9be8ab501ea84c089f1d8ad49a1b20af4b3a80  02-vbl_set_time.nes
787fdaa4dd6c5b6df5f4308fb6d55b57e2c2f69bd5ecdf8ad5c69735db4fcc72  03-vbl_clear_time.nes
84722c75b896c47c8642f83220230fe14f0a31e55e26ecb83c400e6a26d91b32  04-nmi_control.nes
72e515d689d7404ae5779b8c9c4c7b3563a755a94bd44864516f1b03df044482  05-nmi_timing.nes
811dd5997bbf48c2e5687ab06845f17ea76b2be472786596c334137582cc72aa  06-suppression.nes
1ed154363660b5775b112ae63ce9bb4e400ebde2afef4d0ac12fc433efda3702  07-nmi_on_timing.nes
1d2a4093091c8e58a7f99d6a3531bbc6346b52cfc59bcb17ca04c1f2376cf2fc  08-nmi_off_timing.nes
1ac04283021ddd9294cc74ee709c55e20a350dc4815c15a8a93b3654837e858d  09-even_odd_frames.nes
7217d2d172ce11ad45c4da40c2f22201cf0eb758bc2cd8dd39d2cf0a7d4ca83e  10-even_odd_timing.nes"
      ;;
    dmc_dma)
      fetch_checked testdata/dmc_dma_during_read4 \
        "$url/dmc_dma_during_read4" "\
a2e0fa3f6f155cbe0b8c9517b2f6a57f1fd68f13711c11d6d2fe5676c522d7b2  dma_2007_read.nes
54c75d491c685fb4cfff281bcf3e199a41e95f6c523e2b0607d67ba039f19f84  dma_2007_write.nes
c6af72e11c197b449129921a9992db2351d9121bb593b3d0ab71895b646b0ebe  dma_4016_read.nes
779e6e7db863a7405a3dda8723b8517a23d271e78ce4802970fb0a7d3039ce6b  double_2007_read.nes
bc5281ca3f12a6d0ac9fe1a5e727ecc3cac5fc6a47f45ac130d644f0dbd522cf  read_write_2007.nes"
      fetch_checked testdata/sprdma_and_dmc_dma "$url/sprdma_and_dmc_dma" "\
db3199bc1b0bdc07a316b3ab999d8fd8bb361456d2154e364c132cb06a26a10f  sprdma_and_dmc_dma.nes
3789f5134b0561b4344e3f4ce08b4d2a416f67435e083917a80d87fdb9d3583c  sprdma_and_dmc_dma_512.nes"
      ;;
    sprite_hit)
      fetch_checked testdata/sprite_hit_tests \
        "$url/sprite_hit_tests_2005.10.05" "\
51819e8e502bd88fe3b7244198a074dbeef2e848f66c587be04b04f1f0d4bb52  01.basics.nes
125bbb3ce1e67370f1f4559c2ad3221e52a3e98880b9789400292b5f3a8b39e6  02.alignment.nes
9dd57776bc6267fe6183c5521d67cbe3fccc6662ae545eb2c419949bf39644d3  03.corners.nes
5f7142bddb51b7577f93fa22f9f668efebbeea00346d7255089e1863acb9d46a  04.flip.nes
69b329658c17b953f149c2f0de77eb272089df22c815bd2fd3d6f43206791c13  05.left_clip.nes
8e6653fcb869e06873e29e5e4423122ea72ba0bf38f3ba9e39f471420db759a4  06.right_edge.nes
05849956f80267838c5b6556310266b794078a4300841cbb36339fd141905a0b  07.screen_bottom.nes
127fd966b6b32d6d88a53c5f59d7e938827783c9ad056091f119be1c4ab21c71  08.double_height.nes
311698c717e50150edd0b5fd0016c41de686463205c20efb5630d6adb90859fd  09.timing_basics.nes
0f36bc07bfe51c416e3cc1a5231053572aa6b15aa60e6d2fd0568be49b6dc2e9  10.timing_order.nes
5a7c121f6e76617be88a0a7035c0e402293be5c685c95b97190a8d70835736ab  11.edge_timing.nes"
      ;;
    sprite_overflow)
      fetch_checked testdata/sprite_overflow_tests \
        "$url/sprite_overflow_tests" "\
1a6782f63ccb3a3dd1aa6a24272036c9c3aa232c2d1ff0b21e872741a3ee4fe2  1.Basics.nes
6405a7ff1042fe7a50d9bfe521e43460a3251799425bd3e1863b29b67e7cd587  2.Details.nes
2252ec8fc35932b408f409ef9b6863edf084aa871fc10ad180b0ac4c2468ef8c  3.Timing.nes
aebf2199344321465ae0d8dcd81f6c528c7f661f31f1814711365b4e573a8263  4.Obscure.nes
cf994454219696de82794f0b84f2bd63458444d12a1171c85bba8697ab94acb4  5.Emulator.nes"
      ;;
    ppu_open_bus)
      fetch_checked testdata/ppu_open_bus "$url/ppu_open_bus" "\
d4208a3ff6340532dd0fced7f9d408d5b6585853a0ddc9c1f64ee1722ef08e67  ppu_open_bus.nes"
      ;;
    accuracycoin)
      fetch_checked testdata/accuracycoin "$accuracycoin_url" "\
76081aeafa8e0df857eb7cace90a826cb562282aabed3b42123d5b8bd9a9d622  AccuracyCoin.nes"
      ;;
    ppu_timing)
      fetch_checked testdata/vbl_nmi_timing "$url/vbl_nmi_timing" "\
719bf4b4ea9022aad4216b159f59846ea57f98c8bddc5069b70286f5b810e998  1.frame_basics.nes
39231f002784b62e5d0ab67735855198b6b62c6c6ef06b0549333cd818879fb2  2.vbl_timing.nes
268d5e305ab73a29ff524906f92db7da1944763ea3de464e14a44c5b4199049e  3.even_odd_frames.nes
8552a65de49b677cdf7fd419f5ac51f96766786e1e1442f6f9d62c87f4c15c2c  4.vbl_clear_timing.nes
059c8df6a9b41a95e827608f1c0edb496b763e0c2b861f22614f5f228f1e10aa  5.nmi_suppression.nes
4573dcff3c57351b0e6ce76d86334586ba3d1cd6d4f9ec014887e94912f543cf  6.nmi_disable.nes
26a2475828ef9ebd6178129f530a8aaa6f9f1ddd493616f1524d8323d6e56a4c  7.nmi_timing.nes"
      fetch_checked testdata/blargg_ppu_tests \
        "$url/blargg_ppu_tests_2005.09.15b" "\
11c1de16c67795b247169819a34b9d4dd46165478d6de19d7cd6e7311e906a80  palette_ram.nes
4a02958db36d1e1affb6e6b80d556e4a6840847cc42027d2c875fbe917db9f49  power_up_palette.nes
81275795ea64dfe22f05e35ef3316e6cf84eba40fc9538fc637a08bf263a3110  sprite_ram.nes
1a1d3ae8062ce0d4f1f3eafa35bf3c3e5df94fe198e7630a09678a60b03b73a0  vbl_clear_time.nes
a0cde2a3c98d9f62afcba62d4e8f4f4228574ff96ce96fbfdc777e1393c16ee6  vram_access.nes"
      fetch_checked testdata/ppu_read_buffer "$url/ppu_read_buffer" "\
230a52fc557c098eba163801d1b6bbf9f57fe8c5ff79a3f968c804dedb1290ba  test_ppu_read_buffer.nes"
      fetch_checked testdata/oam_read "$url/oam_read" "\
f298973dabeb61ca35007445f7a615f77e87703c958c870986af83b1aabde926  oam_read.nes"
      fetch_checked testdata/oam_stress "$url/oam_stress" "\
95882d72a7acabe928fd277e3b3e0372f21ef3d41e36d7d8fb17fc017a356f70  oam_stress.nes"
      fetch_checked testdata/cpu_dummy_writes "$url/cpu_dummy_writes" "\
7c1d71a38b2e873d0874add8b823ff39b99151bb29f50096d8021787020c566c  cpu_dummy_writes_oam.nes
f59ac329f4872277ccbeff9dd595b901d861af8d53e8a43dcca93bb86752a6b3  cpu_dummy_writes_ppumem.nes"
      fetch_checked testdata/cpu_dummy_reads "$url/cpu_dummy_reads" "\
db4f91b80c5fbc123e7dcb420fb7fea9b8a18613edf4de7f3d1e3ed95e3117c9  cpu_dummy_reads.nes"
      fetch_checked testdata/cpu_exec_space "$url/cpu_exec_space" "\
9f7f24d420033e032f5da0e1eb721cce1d843e032b31973acddb0255ef479251  test_cpu_exec_space_ppuio.nes"
      fetch_checked testdata/mmc3_test "$url/mmc3_test" "\
57c77c66edde8c45e17bda02691dd3c7fd0b270c1ec024dff4e11a7778dfaa37  1-clocking.nes
89e1f16514aafeee90b5ab849dd73dbf1456dbd363ec2e3b798461125a33068a  2-details.nes
dc6779b3d64e27b8d3b2b6dee7a1b528b9b6401ac0e6a9a1d5ab928dcd8ad6bb  3-A12_clocking.nes
0474550dbf811bf1acda2178bf355edd5c100088479a09d881f84994c1690b82  4-scanline_timing.nes
f714089b5d056a50d63854a8d13359914d20d6144d8b25e48f880116ae73d8fd  5-MMC3.nes
e6bdbadf46cc4bf7b26e496ecab44e60a8b1279c1b9cf16df090c9832adf6943  6-MMC6.nes"
      fetch_checked testdata/mmc3_irq_tests "$url/mmc3_irq_tests" "\
699d0644bd2b6ff4c9ba598c9609f4a3da536594b6363585b2caf82cf337ac88  1.Clocking.nes
0af95238b69806c072c28aed0fa8ad812157dfee928a6c9cea8d5420268baade  2.Details.nes
3b936e1079f12bdc5e55aa82def017ddc76fd79e3879ff0478d41ca718302e7c  3.A12_clocking.nes
3369e8f73a96ec97918c6c9440804a369a19256c57df91e62881555f21528894  4.Scanline_timing.nes
6b662c2d08ee4094d89b6d1ddde330e47f81929fb642dc217b6e4c33f8926944  5.MMC3_rev_A.nes
d8a2af42cdafe8046b36109e6f6ff71ca0d7f5d62c7d5953e0aa1d1828a86088  6.MMC3_rev_B.nes"
      ;;
    *)
      echo "unknown argument: $arg" >&2
      exit 2
      ;;
  esac
done
