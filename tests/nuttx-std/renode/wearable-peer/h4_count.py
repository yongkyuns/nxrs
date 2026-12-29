# Renode monitor commands; count UART bytes at the native modeled endpoint.
from Antmicro import Renode

h4_tx_count = [0]
h4_rx_count = [0]

def mc_h4_install(device):
    uart = clr.Convert(device, Renode.Peripherals.UART.IUART)
    def count_byte(_):
        h4_tx_count[0] += 1
    uart.CharReceived += count_byte

def mc_h4_rx_install(device):
    def count_byte(_):
        h4_rx_count[0] += 1
    device.CharReceived += count_byte

def mc_h4_mark(marker):
    print("%s %d %d" % (marker, h4_tx_count[0], h4_rx_count[0]))
