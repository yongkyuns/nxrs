# nPM1300 power status

This driver reads the Nordic PMIC input and charger status over the existing
`embedded-hal` I²C contract. It owns no thread, timer, callback or persistent
buffer and makes no writes to charger settings. An input snapshot uses one
register read; the full PMIC snapshot uses three, and its fields reflect
separate register observations. A bus failure returns the underlying error.
Latched charger errors are independent of the current charger phase and remain
available until another owner clears them.

USB input can remain present during suspend, when it is disconnected from
the system supply. The battery snapshot reports external power as unavailable
until suspend ends.

The chip does not report reliable battery presence. Its charger-complete
flag can cycle even with a disconnected cell. The shared battery contract
therefore explicitly reports unknown presence and gives no percentage;
AXP2101 still distinguishes detected and absent cells. A board-selected
presence source and a qualified cell model would be needed to estimate state
of charge. The charger status is a controller observation, not a cell gauge.
The driver does not configure charging for a reference capacity assumption.

Register references: [TWI addressing](https://docs.nordicsemi.com/r/bundle/ps_npm1300/page/chapters/core_components/ctrl_reg/doc/frontpage.html),
[VBUS status](https://docs.nordicsemi.com/r/bundle/ps_npm1300/page/chapters/core_components/ctrl_reg/doc/sysreg-registers.html-register.vbusinstatus),
[charger status](https://docs.nordicsemi.com/r/bundle/ps_npm1300/page/chapters/core_components/ctrl_reg/doc/charger-registers.html-register.bchgchargestatus),
and [charging cycle](https://docs.nordicsemi.com/r/bundle/ps_npm1300/page/chapters/charger.html-charging_cycle).

`cargo test -p npm1300` verifies the register addresses, power removal,
voltage and charging indications, error propagation, and subsequent recovery
against a deterministic bus. The binding admits the fixed address and
100/400 kHz through ordinary composition; no reference DK profile claims a
wired PMIC. IRQ wake, ADC/fuel-gauge calibration, cell presence, battery life and
charge configuration remain separate qualification work.

For planning only, seven days at 80% usable capacity would allow about 0.95 mA
average for a 200 mAh watch, 0.71 mA for a 150 mAh pendant, and 0.095 mA for a
20 mAh ring. These are capacity budgets with no measured current or selected
cell. Firmware residency and radio duty cycle need to be measured separately.
