// Runs one actor of the linked guest in many tenants of one process at the same time, and prints what each message gave.
// Arguments: kind, deadline in ms, and the messages as in cases.tsv. The last line is good turns and restarts.
#include "oreslang/runtime/TenantVm.hpp"
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>
using namespace oreslang::runtime::vm;
extern "C" const OresVmGuestModule ores_vm_guest_module;

static std::vector<std::uint8_t> message(const std::string& text) {
    if (text == "empty") return {};
    if (text.rfind("bytes:", 0) == 0) return std::vector<std::uint8_t>(std::stoul(text.substr(6)));
    const bool truth = text == "t" || text == "f";
    const long long value = truth ? text == "t" : std::strtoll(text.c_str(), nullptr, 10); // little endian
    std::vector<std::uint8_t> bytes(truth ? 4 : 8);
    std::memcpy(bytes.data(), &value, bytes.size());
    return bytes;
}
static std::string answer(const TurnResult& r) {
    switch (r.status) {
        case Status::GuestError: return "GuestError";
        case Status::ActorRestarted: return "ActorRestarted";
        case Status::ActorTerminated: return "ActorTerminated";
        case Status::Ok: break;
        default: return "status " + std::to_string(static_cast<int>(r.status));
    }
    std::int32_t narrow = 0;
    long long wide = 0;
    if (r.payload.size() == 8) std::memcpy(&wide, r.payload.data(), 8);
    else if (r.payload.size() == 4) { std::memcpy(&narrow, r.payload.data(), 4); wide = narrow; }
    else return "a reply of " + std::to_string(r.payload.size()) + " bytes";
    return std::to_string(wide);
}

int main(int argc, char** argv) {
    constexpr int tenants = 8;
    TenantVmHost host;
    std::vector<VmHandle> vms;
    std::vector<std::vector<std::future<TurnResult>>> turns(tenants);
    for (int t = 0; t < tenants; ++t) {
        VmSpec spec;
        spec.tenant_id = "t" + std::to_string(t);
        spec.module = &ores_vm_guest_module;
        spec.limits.turn_deadline_ms = static_cast<std::uint32_t>(std::stoul(argv[2]));
        auto opened = host.open(spec);
        if (opened.status != Status::Ok) { std::puts("the tenant does not open"); return 1; }
        vms.push_back(opened.handle);
        auto spawned = host.spawn_actor(opened.handle, static_cast<std::uint32_t>(std::stoul(argv[1])));
        if (spawned.status != Status::Ok) { std::puts("the actor does not start"); return 1; }
        for (int i = 3; i < argc; ++i) turns[t].push_back(host.call(spawned.actor, message(argv[i])));
    }
    std::string first;
    for (int t = 0; t < tenants; ++t) {
        std::string all;
        for (auto& turn : turns[t]) all += answer(turn.get()) + " ";
        host.begin_shutdown(vms[t]);
        const VmTerminal end = host.wait_closed(vms[t]);
        all += "| " + std::to_string(end.good_turns) + " " + std::to_string(end.actor_restarts);
        if (end.reason != FailReason::None) all += " and the tenant failed";
        if (t == 0) first = all;
        else if (all != first) { std::printf("tenants differ: %s, %s\n", first.c_str(), all.c_str()); return 1; }
    }
    std::puts(first.c_str());
}
