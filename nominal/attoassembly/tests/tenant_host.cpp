// Runs one actor of the linked guest in many tenants of one process at the same time, and prints what each message gave.
// Arguments: kind, deadline in ms, what the words of a reply are as in actors.tsv, and the messages as in cases.tsv. The last line is good turns and restarts.
#include "oreslang/runtime/TenantVm.hpp"
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <sstream>
#include <string>
#include <thread>
#include <vector>
using namespace oreslang::runtime::vm;
extern "C" const OresVmGuestModule ores_vm_guest_module;

/// A message of words with commas between them, `t` and `f` for 1 and 0, or `-` for no words. A string has ' before it. `start:` marks what an actor
/// is started with.
static std::vector<std::uint8_t> message(std::string text) {
    if (text == "empty") return {};
    if (text.rfind("bytes:", 0) == 0) return std::vector<std::uint8_t>(std::stoul(text.substr(6)));
    const bool start = text.rfind("start:", 0) == 0;
    if (start) text = text.substr(6);
    std::vector<std::int64_t> words{0}; // the first says what the message is
    std::string strings;
    bool tail = false;
    std::stringstream parts(text == "-" ? "" : text);
    for (std::string part; std::getline(parts, part, ',');) {
        if (part[0] == '\'') {
            words.push_back(static_cast<std::int64_t>(strings.size() | (part.size() - 1) << 32));
            strings += part.substr(1);
            tail = true;
            continue;
        }
        words.push_back(part == "t" ? 1 : part == "f" ? 0 : std::strtoll(part.c_str(), nullptr, 10));
    }
    words[0] = static_cast<std::int64_t>(words.size() - 1) | std::int64_t{start} << 16 | std::int64_t{tail} << 17;
    std::vector<std::uint8_t> bytes(8 * words.size()); // little endian
    std::memcpy(bytes.data(), words.data(), bytes.size());
    bytes.insert(bytes.end(), strings.begin(), strings.end());
    return bytes;
}
static std::string answer(const TurnResult& r, const std::string& kinds) {
    switch (r.status) {
        case Status::GuestError: return "GuestError";
        case Status::ActorRestarted: return "ActorRestarted";
        case Status::ActorTerminated: return "ActorTerminated";
        case Status::Ok: break;
        default: return "status " + std::to_string(static_cast<int>(r.status));
    }
    const std::size_t behind = 8 * kinds.size();
    const bool strings = kinds.find('s') != std::string::npos;
    if (r.payload.size() < behind || (!strings && r.payload.size() > behind)) return "a reply of " + std::to_string(r.payload.size()) + " bytes";
    std::vector<std::int64_t> words(kinds.size());
    if (!words.empty()) std::memcpy(words.data(), r.payload.data(), behind);
    const std::string tail(r.payload.begin() + static_cast<std::ptrdiff_t>(behind), r.payload.end());
    std::string all;
    for (std::size_t at = 0; at < words.size(); ++at) {
        if (at > 0) all += ",";
        if (kinds[at] != 's') { all += std::to_string(words[at]); continue; }
        const auto from = static_cast<std::uint64_t>(words[at]) & 0xffffffffu, length = static_cast<std::uint64_t>(words[at]) >> 32;
        if (from + length > tail.size()) return "a string outside the reply";
        all += "'" + tail.substr(from, length);
    }
    return words.empty() ? "-" : all;
}

/// Waits for the turns that the answered ones caused. A tenant that is closing lets no actor send.
static bool settled(const TenantVmHost& host, const VmHandle& vm) {
    for (int i = 0; i < 20000; ++i) {
        const VmSnapshot now = host.snapshot(vm);
        if (now.status != Status::Ok || now.phase != Phase::Running || (now.inflight == 0 && now.running == 0)) return true;
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    return false;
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
        for (int i = 4; i < argc; ++i) turns[t].push_back(host.call(spawned.actor, message(argv[i])));
    }
    const std::string kinds = argv[3];
    std::string first;
    for (int t = 0; t < tenants; ++t) {
        std::string all;
        for (auto& turn : turns[t]) all += answer(turn.get(), kinds) + " ";
        if (!settled(host, vms[t])) { std::puts("the tenant does not come to rest"); return 1; }
        host.begin_shutdown(vms[t]);
        const VmTerminal end = host.wait_closed(vms[t]);
        all += "| " + std::to_string(end.good_turns) + " " + std::to_string(end.actor_restarts);
        if (end.reason != FailReason::None) all += " and the tenant failed";
        if (t == 0) first = all;
        else if (all != first) { std::printf("tenants differ: %s, %s\n", first.c_str(), all.c_str()); return 1; }
    }
    std::puts(first.c_str());
}
