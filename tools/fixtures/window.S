# Benign standalone VM-only test screen. No disk, network or files outside the guest.
.code16
.global _start
_start:
  xor %ax,%ax
  mov %ax,%ds
  mov %ax,%ss
  mov $0x7c00,%sp
  mov $0x0003,%ax
  int $0x10
  # Avoid a blinking cursor invalidating a stable-screen approval.
  mov $0x0100,%ax
  mov $0x2000,%cx
  int $0x10
  mov $banner,%si
text:
  lodsb
  or %al,%al
  jz read_keys
  mov $0x0e,%ah
  mov $0x07,%bx
  int $0x10
  jmp text
read_keys:
  xor %ax,%ax
  int $0x16
  mov $0x0e,%ah
  mov $0x07,%bx
  int $0x10
  jmp read_keys
banner:
  .asciz "Personal Agent | keyboard test on the virtual computer\r\nEnter a sample value > "
.org 510
.short 0xaa55
