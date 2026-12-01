//! Sound: the [`gb_apu::Apu`] in the post-boot state.
//!
//! The bus routes `$FF10-$FF3F` and `$FF76/$FF77` to the APU, ticks it
//! with normal-speed T-cycles (4 per M-cycle, 2 in CGB double speed) and
//! calls [`gb_apu::Apu::div_event`] on each falling edge of DIV bit 4
//! (bit 5 in double speed), which drives the frame sequencer.
//!
//! Reference: Pan Docs, "Power Up Sequence" (hardware registers).

use gb_apu::Apu;

use crate::Model;

/// Post-boot register values `$FF10-$FF25` (Pan Docs). The trigger bit
/// of NR14/NR24/NR34/NR44 is left out so the boot chime does not replay;
/// NR52 therefore reads `$F0` instead of `$F1`.
const POST_BOOT: [(u16, u8); 19] = [
    (0xFF10, 0x80),
    (0xFF11, 0xBF),
    (0xFF12, 0xF3),
    (0xFF13, 0xFF),
    (0xFF14, 0x3F),
    (0xFF16, 0x3F),
    (0xFF17, 0x00),
    (0xFF18, 0xFF),
    (0xFF19, 0x3F),
    (0xFF1A, 0x7F),
    (0xFF1B, 0xFF),
    (0xFF1C, 0x9F),
    (0xFF1D, 0xFF),
    (0xFF1E, 0x3F),
    (0xFF20, 0xFF),
    (0xFF21, 0x00),
    (0xFF22, 0x00),
    (0xFF24, 0x77),
    (0xFF25, 0xF3),
];

/// An APU for `model`, powered on with the post-boot registers.
pub(crate) fn post_boot(model: Model) -> Apu {
    let mut apu = Apu::new(match model {
        // The AGB's GB-mode sound is modeled as the CGB's.
        Model::Cgb | Model::Agb => gb_apu::Model::Cgb,
        Model::Dmg | Model::Dmg0 | Model::Mgb | Model::Sgb | Model::Sgb2 => gb_apu::Model::Dmg,
    });
    apu.write(0xFF26, 0x80);
    for (addr, value) in POST_BOOT {
        apu.write(addr, value);
    }
    if matches!(model, Model::Dmg0 | Model::Dmg | Model::Mgb) {
        // The boot chime leaves channel 1 on (NR52 = `$F1`, Mooneye
        // `boot_hwio-dmg0` and `boot_hwio-dmgABCmgb`). Trigger it at
        // volume 0 and then restore NR12, so it stays on and silent
        // instead of replaying the tail of the chime.
        apu.write(0xFF12, 0x08);
        apu.write(0xFF14, 0xBF);
        apu.write(0xFF12, 0xF3);
    }
    apu
}
