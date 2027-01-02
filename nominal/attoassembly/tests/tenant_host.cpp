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

static std::int64_t word(std::size_t from, std::size_t length) { return static_cast<std::int64_t>(from | length << 32); }
/// A word as it is written. What it is about goes to the end of `tail`.
static std::int64_t written(const std::string& part, std::string& tail) {
    const std::size_t from = tail.size();
    if (part[0] == '\'') {
        tail += part.substr(1);
        return word(from, part.size() - 1);
    }
    if (part[0] == '[') {
        std::vector<std::string> words;
        std::stringstream parts(part.substr(1, part.size() - 2));
        for (std::string one; std::getline(parts, one, ';');) words.push_back(one);
        tail.resize(from + 8 * words.size());
        for (std::size_t at = 0; at < words.size(); ++at) {
            const std::int64_t value = written(words[at], tail);
            std::memcpy(&tail[from + 8 * at], &value, 8);
        }
        return word(from, 8 * words.size());
    }
    return part == "t" ? 1 : part == "f" ? 0 : std::strtoll(part.c_str(), nullptr, 10);
}

/// A message of words with commas between them, `t` and `f` for 1 and 0, or `-` for no words. A string has ' before it, and the words
/// of an array are in brackets with semicolons between them. `start:` marks what an actor is started with.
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
        tail = tail || part[0] == '\'' || part[0] == '[';
        words.push_back(written(part, strings));
    }
    words[0] = static_cast<std::int64_t>(words.size() - 1) | std::int64_t{start} << 16 | std::int64_t{tail} << 17;
    std::vector<std::uint8_t> bytes(8 * words.size()); // little endian
    std::memcpy(bytes.data(), words.data(), bytes.size());
    bytes.insert(bytes.end(), strings.begin(), strings.end());
    return bytes;
}
/// The next word of `words`, whose kind begins at `at`, and then `at` is behind it.
static std::string shown(const std::string& kinds, std::size_t& at, const char* words, const std::string& tail) {
    std::int64_t value;
    std::memcpy(&value, words, 8);
    const char kind = kinds[at++];
    if (kind == 'n') return std::to_string(value);
    const auto from = static_cast<std::uint64_t>(value) & 0xffffffffu, length = static_cast<std::uint64_t>(value) >> 32;
    const bool inside = from + length <= tail.size();
    if (kind == 's') return inside ? "'" + tail.substr(from, length) : "a string outside the reply";
    const std::size_t element = at + 1, end = kinds.find(')', element);
    at = end + 1;
    if (!inside || length % (8 * (end - element)) != 0) return "an array outside the reply";
    std::string all = "[";
    for (std::size_t done = 0, next = element; done < length; done += 8) {
        if (next == end) next = element;
        all += (done > 0 ? ";" : "") + shown(kinds, next, tail.data() + from + done, tail);
    }
    return all + "]";
}
static std::string answer(const TurnResult& r, const std::string& kinds) {
    switch (r.status) {
        case Status::GuestError: return "GuestError";
        case Status::ActorRestarted: return "ActorRestarted";
        case Status::ActorTerminated: return "ActorTerminated";
        case Status::Ok: break;
        default: return "status " + std::to_string(static_cast<int>(r.status));
    }
    std::size_t count = 0; // no array holds another
    for (std::size_t at = 0; at < kinds.size(); ++at, ++count) if (kinds[at] == 'a') at = kinds.find(')', at);
    const std::size_t behind = 8 * count;
    const bool strings = kinds.find_first_of("as") != std::string::npos;
    if (r.payload.size() < behind || (!strings && r.payload.size() > behind)) return "a reply of " + std::to_string(r.payload.size()) + " bytes";
    const std::string tail(r.payload.begin() + static_cast<std::ptrdiff_t>(behind), r.payload.end());
    std::string all;
    for (std::size_t at = 0, done = 0; at < kinds.size(); done += 8) {
        if (done > 0) all += ",";
        all += shown(kinds, at, reinterpret_cast<const char*>(r.payload.data()) + done, tail);
    }
    return kinds.empty() ? "-" : all;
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
        // Nobody gets a reply from the start of an actor.
        for (std::size_t i = 0; i < turns[t].size(); ++i) {
            const bool start = std::string(argv[i + 4]).rfind("start:", 0) == 0;
            all += answer(turns[t][i].get(), start ? "" : kinds) + " ";
        }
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
