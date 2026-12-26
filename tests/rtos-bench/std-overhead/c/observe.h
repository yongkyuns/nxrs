/* SPDX-License-Identifier: MIT */
#ifndef STD_OVERHEAD_OBSERVE_H
#define STD_OVERHEAD_OBSERVE_H

enum phase { Before, Live, After };

#ifdef STD_OVERHEAD_OBSERVE
void std_overhead_observe(unsigned int phase);
#define observe(phase) std_overhead_observe(phase)
#else
#define observe(phase) ((void)(phase))
#endif
#endif
