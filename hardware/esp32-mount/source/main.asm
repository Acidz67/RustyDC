partdown 3
assembly "RS305P ESP32 mount" {
  use mount = part("mount.part")
  use esp = part("esp32.part")
  use lid = part("lid.part")
  use panel = part("panel.part")
  use top_screw = part("screw.part")
  use low_screw = part("screw.part")
  use top_nut = part("nut.part")
  use low_nut = part("nut.part")

  frame esp_at = place(origin: [mount.pcb_top, mount.plate_t + mount.gap, 0], z: [0, 0, 1], x: [1, 0, 0])
  joint esp_seat = fixed(esp_at, esp.seat, same_way: true)
  joint lid_seat = fixed(mount.seat, lid.seat, same_way: true)
  joint panel_seat = fixed(mount.seat, panel.seat, same_way: true)
  frame top_head = place(origin: [0, -panel.thick, mount.hole_gap / 2], z: [0, 1, 0], x: [1, 0, 0])
  frame low_head = place(origin: [0, -panel.thick, -mount.hole_gap / 2], z: [0, 1, 0], x: [1, 0, 0])
  joint top_screw_seat = fixed(top_head, top_screw.seat, same_way: true)
  joint low_screw_seat = fixed(low_head, low_screw.seat, same_way: true)
  frame top_pocket = place(origin: [0, mount.front_skin + 2.4 mm, mount.hole_gap / 2], z: [0, 1, 0], x: [1, 0, 0])
  frame low_pocket = place(origin: [0, mount.front_skin + 2.4 mm, -mount.hole_gap / 2], z: [0, 1, 0], x: [1, 0, 0])
  joint top_nut_seat = fixed(top_pocket, top_nut.seat, same_way: true)
  joint low_nut_seat = fixed(low_pocket, low_nut.seat, same_way: true)
}
