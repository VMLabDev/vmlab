// SPDX-License-Identifier: MIT
// Handwritten adapter. The linked generated model retains its upstream licence.
#include "sail_riscv_model.h"
#include <jsoncons/json.hpp>
#include <algorithm>
#include <fstream>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

using Read = bool (*)(void *, uint64_t, uint8_t *, size_t);
using Write = bool (*)(void *, uint64_t, const uint8_t *, size_t);

// The reservation of the platform, as the C emulator of sail-riscv serves
// it (`ModelImpl` of `c_emulator/riscv_model_impl.cpp`, L1), configured from
// the `platform.reservation` object of the model's configuration. The
// default `PlatformInterface` holds no reservation, and every
// store-conditional of the model fails under it.
struct Model : hart::Model {
    uint64_t set_mask = ~UINT64_C(0);
    bool exact = false;
    bool invalidate_on_same_hart_store = false;
    uint64_t reservation = 0;
    uint64_t reservation_address = 0;
    bool reservation_valid = false;

    unit load_reservation(sbits address, uint64_t) override {
        reservation_address = address.bits;
        reservation = address.bits & set_mask;
        reservation_valid = true;
        return UNIT;
    }
    bool match_reservation(sbits address) override {
        return reservation_valid && (exact ? address.bits == reservation_address
                                           : (address.bits & set_mask) == reservation);
    }
    unit cancel_reservation(unit) override {
        reservation_valid = false;
        return UNIT;
    }
    bool valid_reservation(unit) override { return reservation_valid; }
    unit mem_write_callback(const char *, sbits address, int64_t, lbits) override {
        if (invalidate_on_same_hart_store && match_reservation(address)) reservation_valid = false;
        return UNIT;
    }
};

struct Oracle {
    Model model;
    void *memory;
    Read read;
    Write write;
    std::string error;
    int64_t steps = 0;
    bool initialized = false;
    ~Oracle() { if (initialized) model.model_fini(); }
};

static thread_local Oracle *active = nullptr;
static thread_local std::string last_error;

extern "C" void __wrap_emulator_read_mem(lbits *result, uint64_t, sbits address, const mpz_t count) {
    const size_t n = mpz_get_ui(count);
    if (n > 4096) throw std::runtime_error("oracle memory read exceeds 4096 bytes");
    std::vector<uint8_t> bytes(n);
    if (!active || !active->read(active->memory, address.bits, bytes.data(), n))
        throw std::runtime_error("oracle read outside guest memory");
    result->len = n * 8;
    mpz_import(*result->bits, n, -1, 1, 0, 0, bytes.data());
}
extern "C" void __wrap_emulator_read_mem_ifetch(lbits *r, uint64_t w, sbits a, const mpz_t n) {
    __wrap_emulator_read_mem(r, w, a, n);
}
extern "C" void __wrap_emulator_read_mem_exclusive(lbits *r, uint64_t w, sbits a, const mpz_t n) {
    __wrap_emulator_read_mem(r, w, a, n);
}
extern "C" bool __wrap_emulator_write_mem(uint64_t, sbits address, const mpz_t count, lbits data) {
    const size_t n = mpz_get_ui(count);
    if (n > 4096 || mpz_sizeinbase(*data.bits, 2) > n * 8)
        throw std::runtime_error("invalid oracle memory write width");
    std::vector<uint8_t> bytes(n);
    size_t written = 0;
    mpz_export(bytes.data(), &written, -1, 1, 0, 0, *data.bits);
    if (!active || !active->write(active->memory, address.bits, bytes.data(), n))
        throw std::runtime_error("oracle write outside guest memory");
    return true;
}
extern "C" bool __wrap_emulator_write_mem_exclusive(uint64_t w, sbits a, const mpz_t n, lbits d) {
    return __wrap_emulator_write_mem(w, a, n, d);
}

extern "C" const char *vmlab_oracle_error() { return last_error.c_str(); }

extern "C" void *vmlab_oracle_new(const char *config, uint64_t pc, void *memory, Read read, Write write) {
    try {
        std::ifstream input(config);
        if (!input) throw std::runtime_error("cannot open Sail config");
        auto json = jsoncons::json::parse(input);
        auto text = json.to_string();
        sail_config_set_string(text.c_str());
        auto oracle = std::make_unique<Oracle>();
        oracle->memory = memory; oracle->read = read; oracle->write = write;
        const auto &reservation = json["platform"]["reservation"];
        const auto set_exp = reservation["reservation_set_size_exp"].as<uint64_t>();
        if (set_exp > 12) throw std::runtime_error("reservation set larger than a page");
        oracle->model.set_mask = ~((UINT64_C(1) << set_exp) - 1);
        oracle->model.exact = reservation["require_exact_reservation_addr"].as<bool>();
        oracle->model.invalidate_on_same_hart_store = reservation["invalidate_on_same_hart_store"].as<bool>();
        active = oracle.get();
        oracle->model.model_init();
        oracle->initialized = true;
        if (oracle->model.zxlen != 64) throw std::runtime_error("lockstep requires RV64");
        oracle->model.zset_pc_reset_address(pc);
        oracle->model.zinit_model(config);
        oracle->model.zinit_boot_requirements(UNIT);
        active = nullptr;
        return oracle.release();
    } catch (const std::exception &e) { last_error = e.what(); active = nullptr; return nullptr; }
}

extern "C" void vmlab_oracle_free(Oracle *o) { delete o; }

struct State {
    uint64_t gpr[32], fpr[32], pc;
    uint8_t privilege, virtualized;
};

extern "C" int vmlab_oracle_state(Oracle *o, State *s, bool set) {
    try {
        auto &m = o->model;
        if (set) {
            const auto saved_mstatus = m.zmstatus;
            const auto saved_vsstatus = m.zvsstatus;
            for (int i = 0; i < 32; ++i) {
                m.zwX(i, sbits{64, s->gpr[i]});
                m.zwF(i, sbits{64, s->fpr[i]});
            }
            // wF marks FS dirty. Snapshot restore must preserve supplied status.
            m.zmstatus = saved_mstatus;
            m.zvsstatus = saved_vsstatus;
            m.zPC = sbits{64, s->pc};
            m.znextPC = m.zPC;
            if (s->privilege == 3 && !s->virtualized) m.zcur_privilege = hart::zMachine;
            else if (s->privilege == 1) m.zcur_privilege = s->virtualized ? hart::zVirtualSupervisor : hart::zSupervisor;
            else if (s->privilege == 0) m.zcur_privilege = s->virtualized ? hart::zVirtualUser : hart::zUser;
            else throw std::runtime_error("invalid privilege");
        } else {
            for (int i = 0; i < 32; ++i) { s->gpr[i] = m.zrX(i).bits; s->fpr[i] = m.zrF(i).bits; }
            s->pc = m.zPC.bits;
            s->privilege = m.zcur_privilege == hart::zMachine ? 3 :
                (m.zcur_privilege == hart::zSupervisor || m.zcur_privilege == hart::zVirtualSupervisor ? 1 : 0);
            s->virtualized = m.zcur_privilege == hart::zVirtualUser || m.zcur_privilege == hart::zVirtualSupervisor;
        }
        return 0;
    } catch (const std::exception &e) { last_error = e.what(); return -1; }
}

extern "C" int vmlab_oracle_csr(Oracle *o, uint16_t id, uint64_t *value, bool set) {
    try {
        // Snapshot access bypasses dynamic privilege/FS checks. Reject unknown
        // IDs before calling the generated read_CSR fallback, which terminates.
        // The set: the FP CSRs, the supervisor and machine CSRs of RV64GC with
        // S and U (card C4 of phase 3b), the PMP registers of 16 entries, the
        // machine counters and the HPM events. No read-only CSR: a write of
        // one has no clause in the model.
        const bool known =
            (id >= 0x001 && id <= 0x003) || id == 0x100 || (id >= 0x104 && id <= 0x106) ||
            id == 0x10a || (id >= 0x140 && id <= 0x144) || id == 0x180 ||
            (id >= 0x300 && id <= 0x306) || id == 0x30a || id == 0x320 ||
            (id >= 0x323 && id <= 0x33f) || (id >= 0x340 && id <= 0x344) ||
            id == 0x3a0 || id == 0x3a2 || (id >= 0x3b0 && id <= 0x3bf) ||
            id == 0xb00 || (id >= 0xb02 && id <= 0xb1f);
        if (!known)
            throw std::runtime_error("CSR is outside the adapter's RV64GC comparison set");
        if (set) {
            hart::zresultzIbzCuzK result;
            o->model.zwrite_CSR(&result, id, sbits{64, *value});
        } else *value = o->model.zread_CSR(id).bits;
        return 0;
    } catch (const std::exception &e) { last_error = e.what(); return -1; }
}

extern "C" int vmlab_oracle_step(Oracle *o) {
    try {
        active = o;
        sail_int count;
        CREATE(sail_int)(&count);
        CONVERT_OF(sail_int, mach_int)(&count, o->steps++);
        o->model.ztry_step(count, false);
        KILL(sail_int)(&count);
        o->model.ztick_clock(UNIT);
        active = nullptr;
        if (o->model.have_exception) throw std::runtime_error("Sail model internal exception");
        return 0;
    } catch (const std::exception &e) { last_error = e.what(); active = nullptr; return -1; }
}
