// Fill in the first three, then upload. Keep your copy private: it holds
// your Wi-Fi password.

#define WIFI_NAME ""
#define WIFI_PASSWORD ""

// You choose this one, at least 12 characters. RustyDC asks for it, and so
// does the Arduino IDE when it updates the bridge over Wi-Fi. Anyone who has
// it and is on your network can control the supply.
#define BRIDGE_PASSWORD ""

// The bridge appears on the network as this name with ".local" after it.
#define BRIDGE_NAME "rustydc"

// GPIO numbers. RX listens to the supply and TX talks to it. Both are 3.3 V
// only, see docs/wifi-bridge.md.
#define RX_PIN 16
#define TX_PIN 17

#define SUPPLY_BAUD 9600
#define BRIDGE_PORT 8306
