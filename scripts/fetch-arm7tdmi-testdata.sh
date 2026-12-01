#!/usr/bin/env bash
# Fetch SingleStepTests/ARM7TDMI (MIT, generated from NanoBoyAdvance)
# into the gitignored testdata/arm7tdmi/v1/ folder: 45 binary files
# (`*.json.bin`, one per encoding group, 20,000 cases each, about
# 950 MB). The runner reads the binary format directly, so the
# upstream `transcode_json.py` step is not needed. Pinned to one commit
# so CI caches stay stable. Nothing here runs during `cargo test`;
# crates/arm7tdmi/tests/single_step.rs skips when the data is missing.
#
# Usage: scripts/fetch-arm7tdmi-testdata.sh [STEM...]
#   STEM  file stem such as `arm_mrs` or `thumb_bx`: fetch only those.
# With no arguments, fetches every file. Existing files are kept, so an
# interrupted download can be resumed.
set -euo pipefail
cd "$(dirname "$0")/.."

rev=e3097d88d428752736b949d94c094d5da50f0db6
url=https://raw.githubusercontent.com/SingleStepTests/ARM7TDMI/$rev/v1
dir=testdata/arm7tdmi/v1

all=(
  arm_b_bl arm_bx arm_cdp arm_data_proc_immediate
  arm_data_proc_immediate_shift arm_data_proc_register_shift arm_ldm_stm
  arm_ldr_str_immediate_offset arm_ldr_str_register_offset arm_ldrh_strh
  arm_ldrsb_ldrsh arm_mcr_mrc arm_mrs arm_msr_imm arm_msr_reg arm_mul_mla
  arm_mull_mlal arm_stc_ldc arm_swi arm_swp
  thumb_add_cmp_mov_hi thumb_add_sp_or_pc thumb_add_sub thumb_add_sub_sp
  thumb_b thumb_bcc thumb_bl_blx_prefix thumb_bl_suffix thumb_bx
  thumb_data_proc thumb_ldm_stm thumb_ldr_pc_rel thumb_ldr_str_imm_offset
  thumb_ldr_str_reg_offset thumb_ldr_str_sp_rel
  thumb_ldrb_strb_imm_offset thumb_ldrh_strh_imm_offset
  thumb_ldrh_strh_reg_offset thumb_ldrsb_strb_reg_offset
  thumb_ldrsh_ldrsb_reg_offset thumb_lsl_lsr_asr thumb_mov_cmp_add_sub
  thumb_push_pop thumb_swi thumb_undefined_bcc
)

[ "$#" -eq 0 ] && set -- "${all[@]}"
mkdir -p "$dir"
args=()
for stem in "$@"; do
  case " ${all[*]} " in
    *" $stem "*) ;;
    *)
      echo "unknown file stem: $stem" >&2
      exit 2
      ;;
  esac
  [ -s "$dir/$stem.json.bin" ] && continue
  args+=(-o "$dir/$stem.json.bin" "$url/$stem.json.bin")
done
if [ "${#args[@]}" -gt 0 ]; then
  curl -fsSL --retry 3 --retry-delay 2 --remove-on-error \
    --parallel --parallel-max 8 "${args[@]}"
fi
echo "arm7tdmi: $(find "$dir" -name '*.json.bin' | wc -l) files in $dir"
