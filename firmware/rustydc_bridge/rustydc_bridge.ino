// RustyDC Wi-Fi bridge for ESP32.
//
// Sits on a bench supply's internal serial line in place of its USB board, and
// carries Modbus RTU requests from RustyDC to it. Needs only the "esp32" board
// package by Espressif, version 3 or later. Settings are in config.h.
//
// One connection at a time. It starts with a challenge that has to be answered
// with the password:
//
//   bridge:  RUSTYDC1 <32 hex digits>\n
//   RustyDC: <HMAC-SHA256 of those digits, keyed with the password, in hex>\n
//   bridge:  OK\n, DENIED\n, or BUSY\n if another RustyDC is connected
//
// After that, requests are a number and 8 bytes of Modbus RTU, and replies are
// the same number, a length and the RTU bytes. If the supply stays silent, so
// does the bridge.

#include <ArduinoOTA.h>
#include <WiFi.h>
#include <psa/crypto.h>

#include "config.h"

static_assert(sizeof(WIFI_NAME) > 1, "Set WIFI_NAME in config.h");
static_assert(sizeof(BRIDGE_PASSWORD) > 12,
              "Set BRIDGE_PASSWORD in config.h to at least 12 characters");

const uint32_t LOGIN_MS = 3000;
// Another RustyDC may take over a connection that has been quiet this long, so
// that a computer that vanished does not lock everyone out.
const uint32_t QUIET_MS = 5000;
// RustyDC gives up on a request after 500 ms.
const uint32_t REPLY_MS = 350;
const size_t REQUEST_LEN = 8;

WiFiServer server(BRIDGE_PORT);

WiFiClient guest;  // Has not given the password yet.
uint32_t guestSince;
String guestExpected;
String guestAnswer;

WiFiClient user;  // Has.
uint32_t userLastSeen;

uint16_t crc16(const uint8_t *data, size_t len) {
  uint16_t crc = 0xFFFF;
  while (len--) {
    crc ^= *data++;
    for (int i = 0; i < 8; i++) crc = crc & 1 ? (crc >> 1) ^ 0xA001 : crc >> 1;
  }
  return crc;
}

String toHex(const uint8_t *data, size_t len) {
  String text;
  char digits[3];
  while (len--) {
    snprintf(digits, sizeof digits, "%02x", *data++);
    text += digits;
  }
  return text;
}

// Empty if it could not be worked out, which must never count as a match.
String expectedAnswer(const String &challenge) {
  const char *password = BRIDGE_PASSWORD;
  psa_key_attributes_t attributes = PSA_KEY_ATTRIBUTES_INIT;
  psa_set_key_type(&attributes, PSA_KEY_TYPE_HMAC);
  psa_set_key_usage_flags(&attributes, PSA_KEY_USAGE_SIGN_MESSAGE);
  psa_set_key_algorithm(&attributes, PSA_ALG_HMAC(PSA_ALG_SHA_256));
  psa_key_id_t key;
  if (psa_import_key(&attributes, (const uint8_t *)password, strlen(password),
                     &key) != PSA_SUCCESS) {
    return "";
  }
  uint8_t mac[32];
  size_t len = 0;
  psa_status_t status = psa_mac_compute(
      key, PSA_ALG_HMAC(PSA_ALG_SHA_256), (const uint8_t *)challenge.c_str(),
      challenge.length(), mac, sizeof mac, &len);
  psa_destroy_key(key);
  return status == PSA_SUCCESS && len == sizeof mac ? toHex(mac, len) : "";
}

// Takes the same time wherever the difference is, so timing gives no hints.
bool sameText(const String &a, const String &b) {
  if (a.length() != b.length() || a.length() == 0) return false;
  uint8_t difference = 0;
  for (size_t i = 0; i < a.length(); i++) difference |= a[i] ^ b[i];
  return difference == 0;
}

void greet() {
  guest = server.accept();
  if (!guest) return;
  guest.setNoDelay(true);
  guestSince = millis();
  guestAnswer = "";
  uint8_t random[16];
  esp_fill_random(random, sizeof random);
  String challenge = toHex(random, sizeof random);
  guestExpected = expectedAnswer(challenge);
  guest.print("RUSTYDC1 " + challenge + "\n");
}

void dismiss(const char *why) {
  guest.print(why);
  guest.stop();
}

void checkGuest() {
  while (guest.available()) {
    char c = guest.read();
    if (c != '\n') {
      guestAnswer += c;
      if (guestAnswer.length() > 64) return dismiss("DENIED\n");
      continue;
    }
    if (!sameText(guestAnswer, guestExpected)) return dismiss("DENIED\n");
    if (user.connected() && millis() - userLastSeen < QUIET_MS) {
      return dismiss("BUSY\n");
    }
    user.stop();
    guest.print("OK\n");
    user = guest;
    guest = WiFiClient();
    userLastSeen = millis();
    return;
  }
  if (!guest.connected() || millis() - guestSince > LOGIN_MS) guest.stop();
}

// Send a request to the supply and collect its reply. Returns the reply's
// length, or 0 if none came.
size_t askSupply(const uint8_t *request, uint8_t *reply) {
  // Leave the pause that Modbus RTU needs between messages.
  delay(5);
  while (Serial2.available()) Serial2.read();
  Serial2.write(request, REQUEST_LEN);
  size_t wanted = request[1] == 0x03 ? 5 + 2 * request[5] : REQUEST_LEN;
  size_t got = 0;
  uint32_t start = millis();
  while (got < wanted) {
    if (millis() - start > REPLY_MS) return 0;
    if (!Serial2.available()) {
      delay(1);
      continue;
    }
    reply[got++] = Serial2.read();
    // A refusal is always five bytes.
    if (got == 2 && reply[1] & 0x80) wanted = 5;
  }
  return got;
}

void serveUser() {
  if (user.available() < (int)(1 + REQUEST_LEN)) {
    if (!user.connected()) user.stop();
    return;
  }
  uint8_t message[1 + REQUEST_LEN];
  user.read(message, sizeof message);
  userLastSeen = millis();
  const uint8_t *request = message + 1;
  uint16_t crc = crc16(request, REQUEST_LEN - 2);
  bool read = request[1] == 0x03 && request[4] == 0 && request[5] >= 1 &&
              request[5] <= 125;
  // Only what RustyDC sends may reach the supply. Anything else means the two
  // are out of step, so start again.
  if (!(read || request[1] == 0x06) || request[6] != (crc & 0xFF) ||
      request[7] != crc >> 8) {
    user.stop();
    return;
  }
  uint8_t reply[2 + 255];
  size_t len = askSupply(request, reply + 2);
  if (len == 0) return;
  reply[0] = message[0];
  reply[1] = len;
  user.write(reply, 2 + len);
}

// Why the last attempt to join the Wi-Fi network failed, or 0.
volatile int refusal = 0;

const char *explainRefusal(int reason) {
  switch (reason) {
    case 0:
      return "no answer from the router";
    case WIFI_REASON_NO_AP_FOUND:
      return "no network with that name was found on 2.4 GHz";
    case WIFI_REASON_AUTH_EXPIRE:
    case WIFI_REASON_AUTH_FAIL:
    case WIFI_REASON_4WAY_HANDSHAKE_TIMEOUT:
    case WIFI_REASON_HANDSHAKE_TIMEOUT:
      return "most likely the Wi-Fi password is wrong";
    case WIFI_REASON_NO_AP_FOUND_W_COMPATIBLE_SECURITY:
    case WIFI_REASON_NO_AP_FOUND_IN_AUTHMODE_THRESHOLD:
      return "the network's security type does not suit, WPA2 is best";
    default:
      return "look up the reason number under ESP-IDF Wi-Fi reason codes";
  }
}

bool joinWifi() {
  Serial.printf("Joining \"%s\"...\n", WIFI_NAME);
  refusal = 0;
  WiFi.begin(WIFI_NAME, WIFI_PASSWORD);
  uint32_t start = millis();
  while (millis() - start < 15000) {
    if (WiFi.status() == WL_CONNECTED) return true;
    delay(100);
  }
  // Read it now, because giving up counts as a disconnection too.
  int reason = refusal;
  WiFi.disconnect();
  Serial.printf("Could not join: %s (reason %d).\n", explainRefusal(reason),
                reason);
  return false;
}

void listNetworks() {
  Serial.println("2.4 GHz networks in range:");
  int count = WiFi.scanNetworks();
  for (int i = 0; i < count; i++) {
    Serial.printf("  \"%s\", signal %d dBm, channel %d, security type %d%s\n",
                  WiFi.SSID(i).c_str(), (int)WiFi.RSSI(i),
                  (int)WiFi.channel(i), (int)WiFi.encryptionType(i),
                  WiFi.SSID(i) == WIFI_NAME ? "  <- yours" : "");
  }
  if (count <= 0) Serial.println("  none");
  WiFi.scanDelete();
}

void setup() {
  Serial.begin(115200);
  Serial2.begin(SUPPLY_BAUD, SERIAL_8N1, RX_PIN, TX_PIN);
  psa_crypto_init();

  WiFi.mode(WIFI_STA);
  WiFi.setHostname(BRIDGE_NAME);
  // Saving power makes every reply late.
  WiFi.setSleep(false);
  // Choose the strongest access point if several share the name.
  WiFi.setScanMethod(WIFI_ALL_CHANNEL_SCAN);
  WiFi.setSortMethod(WIFI_CONNECT_AP_BY_SIGNAL);
  WiFi.onEvent(
      [](arduino_event_id_t, arduino_event_info_t info) {
        refusal = info.wifi_sta_disconnected.reason;
      },
      ARDUINO_EVENT_WIFI_STA_DISCONNECTED);
  while (!joinWifi()) listNetworks();
  Serial.printf("Ready at %s.local or %s, signal %d dBm\n", BRIDGE_NAME,
                WiFi.localIP().toString().c_str(), (int)WiFi.RSSI());

  // Also announces the name on the network.
  ArduinoOTA.setHostname(BRIDGE_NAME);
  ArduinoOTA.setPassword(BRIDGE_PASSWORD);
  ArduinoOTA.begin();
  server.begin();
  server.setNoDelay(true);
}

void loop() {
  ArduinoOTA.handle();
  if (guest) {
    checkGuest();
  } else {
    greet();
  }
  if (user) serveUser();
  delay(1);
}
