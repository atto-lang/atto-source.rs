# Mail that is text or an enum with fields: `atto.mail_bytes.v1`

Every actor runs in its own instance with its own memory, and `actor_send`
carries one number. So the host carries text, and enums with fields, as bytes. A
program without such mail has none of what follows.

## What a module has

| Name | Meaning |
| --- | --- |
| Custom section `atto.mail_bytes.v1` | The number of actors (LEB128), then one byte per actor in `atto.actors` order: `0` a number, `1` text, `2` an enum with fields. At least one is not 0. |
| Import `atto.actor_send_bytes(i32 ref, i64 bytes)` | Only if the program sends such mail. `bytes` is `offset << 32 \| length`, read as unsigned. |

The memory of a module with this section has 16 pages, minimum and maximum, so
it cannot grow. The last page, from offset 983,040, is the inbox. Nothing of the
guest lies in it.

## What the host does

- **Kinds.** `actor_send` is only for actors of kind 0, `actor_send_bytes` only
  for kinds 1 and 2. Anything else is refused before it is queued.
- **Sending.** `offset + length` must lie in the sender's memory and `length`
  must be at most 65,536. The host copies the bytes during the call; the guest
  uses that memory again right after it.
- **Delivering.** The host writes the bytes to the start of the inbox and calls
  `actor_receive`, or `atto_actor_receive` for a receive that waits, with
  `value = 983040 << 32 | length`. Empty text has length 0 and the same offset.
  Then it zeroes the bytes.
- The guest copies the message before that call returns, also if the receive
  waits. So one inbox is enough for any number of waiting messages. Their copies
  are in the heap of the actor until no message waits any more. With long
  messages the heap is full (panic 3) before a host reaches its own limit of
  waiting messages: 15 messages of 65,536 bytes are more than it can hold.
- If the call traps, the instance is finished, as after any other trap.

The host does not need to look at the bytes. The guest checks all of them: text
is well-formed UTF-8, and a record is exactly as described below. If not, it
traps with `unreachable` and `panic_code` stays 0.

A message that would be longer than 65,536 bytes, or does not fit in the free
heap of the sender, is panic 3 in the sender. Nothing is sent.

## The bytes of an enum

Everything is little-endian and a multiple of 8 bytes.

1. The number of records (`i32`), then 0 (`i32`).
2. The records. Each one comes after the records that it refers to, and the last
   one is the message.

A record has its variant (`i32`) and its type (`i32`), then 8 bytes per field of
the variant:

| Field | 8 bytes |
| --- | --- |
| `int` | the number |
| `float` | the IEEE 754 number |
| `bool`, enum without fields | 0 or 1, or the number of the variant |
| `string` | its length; the text follows the record, in the order of the fields, each padded to 8 bytes |
| enum with fields | the number of an earlier record, from 0 |

The numbers of types belong to one module, so these bytes are not a format for
files or for other programs. A value that is used in two places is sent once.
