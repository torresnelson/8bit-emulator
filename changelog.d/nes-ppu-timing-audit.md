Category: Added
Group: NES

- `nes-core`: a PPU timing audit runner, `tests/ppu_timing_test.rs`,
  with 32 more blargg-era ROMs fetched by the new `ppu_timing`
  target of `scripts/fetch-nes-testdata.sh` (SHA-256 checked):
  `vbl_nmi_timing`, `blargg_ppu_tests_2005.09.15b`,
  `ppu_read_buffer`, `oam_read`, `oam_stress`, `cpu_dummy_writes`,
  `cpu_dummy_reads`, `cpu_exec_space` (PPU I/O), the older
  `mmc3_test` and `mmc3_irq_tests`. Every result is pinned: all
  pass except `power_up_palette` (one console's palette),
  `5.MMC3_rev_A` and `6-MMC6` (other chip revisions).
