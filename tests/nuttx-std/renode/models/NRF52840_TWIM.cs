// Transaction-level TWIM EasyDMA model for the nRF52840 register interface.
// It models complete byte transfers and interrupt events, without bus timing.
using System;
using Antmicro.Renode.Core;
using Antmicro.Renode.Core.Structure;
using Antmicro.Renode.Logging;
using Antmicro.Renode.Peripherals.Bus;

namespace Antmicro.Renode.Peripherals.I2C
{
    public class NRF52840_TWIM : SimpleContainer<II2CPeripheral>, IDoubleWordPeripheral, IKnownSize
    {
        public NRF52840_TWIM(IMachine machine) : base(machine)
        {
            IRQ = new GPIO();
        }

        public GPIO IRQ { get; }
        public long Size => 0x1000;

        public override void Reset()
        {
            Array.Clear(registers, 0, registers.Length);
            interruptEnable = 0;
            selected = null;
            IRQ.Unset();
        }

        public uint ReadDoubleWord(long offset)
        {
            if(offset == 0x300 || offset == 0x304 || offset == 0x308)
            {
                return interruptEnable;
            }
            return offset >= 0 && offset < Size ? registers[offset / 4] : 0;
        }

        public void WriteDoubleWord(long offset, uint value)
        {
            if(offset < 0 || offset >= Size)
            {
                return;
            }
            switch(offset)
            {
            case 0x000: // TASKS_STARTRX
                if((value & 1) != 0) Transfer(true);
                break;
            case 0x008: // TASKS_STARTTX
                if((value & 1) != 0) Transfer(false);
                break;
            case 0x014: // TASKS_STOP
                if((value & 1) != 0) Stop();
                break;
            case 0x300: interruptEnable = value; break;
            case 0x304: interruptEnable |= value; break;
            case 0x308: interruptEnable &= ~value; break;
            case 0x4c4: registers[offset / 4] &= ~value; break; // ERRORSRC W1C
            case 0x104: // STOPPED
            case 0x124: // ERROR
            case 0x14c: // RXSTARTED
            case 0x150: // TXSTARTED
            case 0x15c: // LASTRX
            case 0x160: // LASTTX
            case 0x200: // SHORTS
            case 0x500: // ENABLE
            case 0x508: // PSEL.SCL
            case 0x50c: // PSEL.SDA
            case 0x524: // FREQUENCY
            case 0x534: // RXD.PTR
            case 0x538: // RXD.MAXCNT
            case 0x544: // TXD.PTR
            case 0x548: // TXD.MAXCNT
            case 0x588: // ADDRESS
                registers[offset / 4] = value;
                break;
            case 0x540: // RXD.LIST
            case 0x550: // TXD.LIST
                if(value != 0) this.Log(LogLevel.Warning, "DMA lists are not modeled");
                break;
            default:
                this.Log(LogLevel.Warning, "Unhandled TWIM write to 0x{0:X}", offset);
                break;
            }
            UpdateInterrupts();
        }

        private void Transfer(bool read, bool repeated = false)
        {
            if(ReadDoubleWord(0x500) != 6) // ENABLE: TWIM
            {
                this.Log(LogLevel.Warning, "TWIM transfer while disabled");
                return;
            }
            if(!TryGetByAddress((int)(ReadDoubleWord(0x588) & 0x7f), out selected))
            {
                registers[0x4c4 / 4] |= 2; // ANACK
                registers[0x124 / 4] = 1; // EVENTS_ERROR
                return;
            }
            var pointer = ReadDoubleWord(read ? 0x534 : 0x544);
            var count = (int)(ReadDoubleWord(read ? 0x538 : 0x548) & 0xffff);
            var amount = read ? 0x53c : 0x54c;
            registers[amount / 4] = 0;
            if(count != 0 && (pointer < 0x20000000 || (ulong)pointer + (uint)count > 0x20040000))
            {
                registers[0x4c4 / 4] |= 1; // OVERRUN
                registers[0x124 / 4] = 1;
                return;
            }
            registers[(read ? 0x14c : 0x150) / 4] = 1;
            if(read)
            {
                var bytes = selected.Read(count);
                if(bytes.Length != count)
                {
                    registers[0x4c4 / 4] |= 1;
                    registers[0x124 / 4] = 1;
                    return;
                }
                if(count != 0) machine.SystemBus.WriteBytes(bytes, pointer);
            }
            else
            {
                selected.Write(count == 0 ? new byte[0] : machine.SystemBus.ReadBytes(pointer, count));
            }
            registers[amount / 4] = (uint)count;
            registers[(read ? 0x15c : 0x160) / 4] = 1;
            // A combined write/read or read/write group generates a repeated
            // START with no FinishTransmission between its two phases.
            if(!repeated && (ReadDoubleWord(0x200) & (read ? (1u << 10) : (1u << 7))) != 0)
            {
                Transfer(!read, true);
            }
            else if((ReadDoubleWord(0x200) & (read ? (1u << 12) : (1u << 9))) != 0)
            {
                Stop();
            }
        }

        private void Stop()
        {
            selected?.FinishTransmission();
            selected = null;
            registers[0x104 / 4] = 1;
        }

        private void UpdateInterrupts()
        {
            IRQ.Set((registers[0x104 / 4] != 0 && (interruptEnable & (1u << 1)) != 0)
                 || (registers[0x124 / 4] != 0 && (interruptEnable & (1u << 9)) != 0)
                 || (registers[0x14c / 4] != 0 && (interruptEnable & (1u << 19)) != 0)
                 || (registers[0x150 / 4] != 0 && (interruptEnable & (1u << 20)) != 0)
                 || (registers[0x15c / 4] != 0 && (interruptEnable & (1u << 23)) != 0)
                 || (registers[0x160 / 4] != 0 && (interruptEnable & (1u << 24)) != 0));
        }

        private readonly uint[] registers = new uint[0x1000 / 4];
        private II2CPeripheral selected;
        private uint interruptEnable;
    }
}
