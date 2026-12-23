#include "vaca_gc.h"

#include <stddef.h>
#include <stdint.h>

static const char *held;
static const char **pinned_slot;
static const char **pinned_slots[2];

void native_pin(const char *text) {
    held = text;
    vaca_gc_pin(held);
}

void native_pin_at(const char *text, int64_t offset) {
    held = text + offset;
    vaca_gc_pin(held);
}

const char *native_held(void) {
    return held;
}

void native_unpin(void) {
    vaca_gc_unpin(held);
    held = NULL;
}

void native_pin_slot(const char **slot) {
    pinned_slot = slot;
    vaca_gc_pin(slot);
}

const char *native_pinned_slot_text(void) {
    return *pinned_slot;
}

void native_unpin_slot(void) {
    vaca_gc_unpin(pinned_slot);
    pinned_slot = NULL;
}

void native_pin_slot_at(const char **slot, int64_t index) {
    if (index < 0 || index >= 2) {
        return;
    }
    pinned_slots[index] = slot;
    vaca_gc_pin(slot);
}

const char *native_pinned_slot_text_at(int64_t index) {
    if (index < 0 || index >= 2 || !pinned_slots[index]) {
        return "";
    }
    return *pinned_slots[index];
}

void native_unpin_slot_at(int64_t index) {
    if (index < 0 || index >= 2 || !pinned_slots[index]) {
        return;
    }
    vaca_gc_unpin(pinned_slots[index]);
    pinned_slots[index] = NULL;
}
