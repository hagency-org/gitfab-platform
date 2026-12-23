// Standalone loopback-only fixture. Device code supplies compute() and device.
#pragma once

#include <arpa/inet.h>
#include <sys/socket.h>
#include <unistd.h>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <string_view>

constexpr size_t elements = 4096;
static bool compute(unsigned *output);

static std::string setting(const char *key) {
    auto value = std::getenv(key);
    return value ? value : "";
}

static void reply(int client, const std::string &info) {
    timeval timeout{2, 0};
    setsockopt(client, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout);
    setsockopt(client, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof timeout);
    char buffer[2048];
    auto n = recv(client, buffer, sizeof buffer, 0);
    if (n < 1) return;
    std::string_view req(buffer, size_t(n));
    std::string body;
    if (req.find("GET /health ") == 0)
        body = R"({"status":"ok"})";
    else if (req.find("GET /version ") == 0)
        body = "{" + info + "}";
    else if (req.find("GET /device ") == 0)
        body = "{" + info + ",\"device\":\"" + device + "\",\"verified\":true,\"elements\":4096}";
    auto response = std::string(body.empty() ? "HTTP/1.1 404 Not Found" : "HTTP/1.1 200 OK") +
        "\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: " +
        std::to_string(body.size()) + "\r\n\r\n" + body;
    send(client, response.data(), response.size(), 0);
}

int main(int argc, char **argv) {
    if (setting("GITFAB_DEVICE") != device) return 2;
    unsigned output[elements]{};
    if (!compute(output)) return 3;
    for (unsigned i = 0; i < elements; i++)
        if (output[i] != i * i + 7) return 4;
    if (argc != 2) return 2;
    if (!std::strcmp(argv[1], "--test")) {
        std::printf("%s %zu verified\n", device, elements);
        return 0;
    }
    if (std::strcmp(argv[1], "serve")) return 2;
    auto version = setting("DEMO_RELEASE_VERSION"), sha = setting("DEMO_GIT_SHA");
    auto port = setting("PORT");
    if (port.empty() || port.size() > 5 || port.find_first_not_of("0123456789") != port.npos ||
        std::stoi(port) < 1024 || std::stoi(port) > 65535 ||
        sha.size() != 40 || sha.find_first_not_of("0123456789abcdef") != sha.npos ||
        version.empty() || version.size() > 96 || version.find_first_not_of(
            "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._-") != version.npos) return 2;
    auto info = "\"version\":\"" + version + "\",\"git_sha\":\"" + sha + "\"";
    auto server = socket(AF_INET, SOCK_STREAM, 0);
    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons(std::stoi(port));
    if (server < 0 || bind(server, reinterpret_cast<sockaddr *>(&addr), sizeof addr) ||
        listen(server, 8)) return 5;
    std::signal(SIGPIPE, SIG_IGN);
    for (;;) {
        auto client = accept(server, nullptr, nullptr);
        if (client < 0) return 6;
        reply(client, info);
        close(client);
    }
}
