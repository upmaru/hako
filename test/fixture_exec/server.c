#define _POSIX_C_SOURCE 200809L

#include <arpa/inet.h>
#include <dlfcn.h>
#include <errno.h>
#include <netdb.h>
#include <netinet/in.h>
#include <openssl/err.h>
#include <openssl/ssl.h>
#include <openssl/x509v3.h>
#include <signal.h>
#include <spawn.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

static volatile sig_atomic_t g_stop = 0;
static volatile sig_atomic_t g_sighup_count = 0;
static volatile sig_atomic_t g_sigusr1_count = 0;
static volatile sig_atomic_t g_sigusr2_count = 0;

static void handle_signal(int sig) {
    if (sig == SIGTERM || sig == SIGINT || sig == SIGQUIT) {
        g_stop = 1;
    } else if (sig == SIGHUP) {
        g_sighup_count++;
    } else if (sig == SIGUSR1) {
        g_sigusr1_count++;
    } else if (sig == SIGUSR2) {
        g_sigusr2_count++;
    }
}

static void install_signal_handlers(void) {
    struct sigaction sa;
    memset(&sa, 0, sizeof(sa));
    sa.sa_handler = handle_signal;
    sigemptyset(&sa.sa_mask);
    sa.sa_flags = 0; /* No SA_RESTART so accept() wakes immediately on signals */

    sigaction(SIGTERM, &sa, NULL);
    sigaction(SIGINT, &sa, NULL);
    sigaction(SIGQUIT, &sa, NULL);
    sigaction(SIGHUP, &sa, NULL);
    sigaction(SIGUSR1, &sa, NULL);
    sigaction(SIGUSR2, &sa, NULL);
    signal(SIGPIPE, SIG_IGN);
}

typedef const char *(*sodium_version_fn)(void);

static bool probe_libsodium(char *vsn_buf, size_t vsn_len) {
    const char *candidates[] = {"libsodium.so", "libsodium.so.26", "libsodium.so.23", NULL};
    void *handle = NULL;
    for (int i = 0; candidates[i] != NULL; i++) {
        dlerror();
        handle = dlopen(candidates[i], RTLD_NOW | RTLD_LOCAL);
        if (handle != NULL) {
            break;
        }
    }
    if (!handle) {
        vsn_buf[0] = '\0';
        return false;
    }
    sodium_version_fn fn = (sodium_version_fn)dlsym(handle, "sodium_version_string");
    if (!fn) {
        dlclose(handle);
        vsn_buf[0] = '\0';
        return false;
    }
    const char *v = fn();
    snprintf(vsn_buf, vsn_len, "%s", v ? v : "");
    dlclose(handle);
    return vsn_buf[0] != '\0';
}

static void check_dns_and_tls(bool *dns_ok, bool *tls_ok) {
    *dns_ok = false;
    *tls_ok = false;

    const char *host = getenv("FIXTURE_TLS_HOST");
    const char *port_str = getenv("FIXTURE_TLS_PORT");
    const char *ca_path = getenv("FIXTURE_TLS_CA");
    if (!host || !host[0] || !port_str || !port_str[0] || !ca_path || !ca_path[0]) {
        return;
    }

    struct addrinfo hints;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_INET;
    hints.ai_socktype = SOCK_STREAM;

    struct addrinfo *res = NULL;
    if (getaddrinfo(host, port_str, &hints, &res) != 0 || !res) {
        return;
    }

    int fd = -1;
    for (struct addrinfo *p = res; p != NULL; p = p->ai_next) {
        struct sockaddr_in *sin = (struct sockaddr_in *)p->ai_addr;
        if (ntohl(sin->sin_addr.s_addr) != INADDR_LOOPBACK) {
            *dns_ok = true;
        }
        fd = socket(p->ai_family, p->ai_socktype, p->ai_protocol);
        if (fd >= 0) {
            struct timeval tv = {.tv_sec = 5, .tv_usec = 0};
            setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
            setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
            if (connect(fd, p->ai_addr, p->ai_addrlen) == 0) {
                break;
            }
            close(fd);
            fd = -1;
        }
    }
    freeaddrinfo(res);

    if (fd < 0) {
        return;
    }

    SSL_CTX *ctx = SSL_CTX_new(TLS_client_method());
    if (!ctx) {
        close(fd);
        return;
    }
    SSL_CTX_set_verify(ctx, SSL_VERIFY_PEER, NULL);
    if (SSL_CTX_load_verify_locations(ctx, ca_path, NULL) != 1) {
        SSL_CTX_free(ctx);
        close(fd);
        return;
    }

    SSL *ssl = SSL_new(ctx);
    if (!ssl) {
        SSL_CTX_free(ctx);
        close(fd);
        return;
    }
    SSL_set_fd(ssl, fd);
    SSL_set_tlsext_host_name(ssl, host);
    X509_VERIFY_PARAM *param = SSL_get0_param(ssl);
    X509_VERIFY_PARAM_set_hostflags(param, X509_CHECK_FLAG_NO_PARTIAL_WILDCARDS);
    X509_VERIFY_PARAM_set1_host(param, host, 0);

    if (SSL_connect(ssl) == 1 && SSL_get_verify_result(ssl) == X509_V_OK) {
        const char *ping = "ping\n";
        if (SSL_write(ssl, ping, (int)strlen(ping)) == (int)strlen(ping)) {
            char reply[32];
            int n = SSL_read(ssl, reply, (int)sizeof(reply) - 1);
            if (n > 0) {
                reply[n] = '\0';
                if (strcmp(reply, "pong\n") == 0) {
                    *tls_ok = true;
                }
            }
        }
    }

    SSL_shutdown(ssl);
    SSL_free(ssl);
    SSL_CTX_free(ctx);
    close(fd);
}

static int run_tls_echo_server(int port, const char *cert_path, const char *key_path) {
    install_signal_handlers();

    SSL_CTX *ctx = SSL_CTX_new(TLS_server_method());
    if (!ctx) {
        fprintf(stderr, "SSL_CTX_new failed\n");
        return 1;
    }
    if (SSL_CTX_use_certificate_file(ctx, cert_path, SSL_FILETYPE_PEM) <= 0 ||
        SSL_CTX_use_PrivateKey_file(ctx, key_path, SSL_FILETYPE_PEM) <= 0) {
        ERR_print_errors_fp(stderr);
        SSL_CTX_free(ctx);
        return 1;
    }

    int listen_fd = socket(AF_INET, SOCK_STREAM, 0);
    if (listen_fd < 0) {
        perror("socket");
        SSL_CTX_free(ctx);
        return 1;
    }
    int opt = 1;
    setsockopt(listen_fd, SOL_SOCKET, SO_REUSEADDR, &opt, sizeof(opt));

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_ANY);
    addr.sin_port = htons((uint16_t)port);

    if (bind(listen_fd, (struct sockaddr *)&addr, sizeof(addr)) != 0 ||
        listen(listen_fd, 16) != 0) {
        perror("bind/listen");
        close(listen_fd);
        SSL_CTX_free(ctx);
        return 1;
    }

    printf("tls_echo_server listening on %d\n", port);
    fflush(stdout);

    while (!g_stop) {
        int client_fd = accept(listen_fd, NULL, NULL);
        if (client_fd < 0) {
            if (errno == EINTR) {
                continue;
            }
            break;
        }
        SSL *ssl = SSL_new(ctx);
        SSL_set_fd(ssl, client_fd);
        if (SSL_accept(ssl) == 1) {
            char buf[64];
            int n = SSL_read(ssl, buf, (int)sizeof(buf) - 1);
            if (n > 0) {
                buf[n] = '\0';
                if (strcmp(buf, "ping\n") == 0) {
                    SSL_write(ssl, "pong\n", 5);
                }
            }
        }
        SSL_shutdown(ssl);
        SSL_free(ssl);
        close(client_fd);
    }

    close(listen_fd);
    SSL_CTX_free(ctx);
    return 0;
}

static void json_escape(const char *src, char *dst, size_t dst_len) {
    size_t j = 0;
    for (size_t i = 0; src && src[i] != '\0' && j + 2 < dst_len; i++) {
        char c = src[i];
        if (c == '"' || c == '\\') {
            if (j + 3 >= dst_len) break;
            dst[j++] = '\\';
            dst[j++] = c;
        } else if (c == '\n' || c == '\r' || c == '\t') {
            continue;
        } else {
            dst[j++] = c;
        }
    }
    dst[j] = '\0';
}

static void read_marker(char *buf, size_t buf_len) {
    const char *path = getenv("PRE_START_MARKER_PATH");
    if (!path || !path[0]) {
        path = "/tmp/fixture_exec_pre_start";
    }
    FILE *f = fopen(path, "r");
    if (!f) {
        snprintf(buf, buf_len, "missing");
        return;
    }
    if (!fgets(buf, (int)buf_len, f)) {
        snprintf(buf, buf_len, "missing");
    } else {
        size_t len = strlen(buf);
        while (len > 0 && (buf[len - 1] == '\n' || buf[len - 1] == '\r')) {
            buf[--len] = '\0';
        }
    }
    fclose(f);
}

static int run_shell_probe(void) {
    /* 1. Documented shell-dependent call: C system() fails with status 127 when /bin/sh is absent. */
    int sys_rc = system("echo should_not_run");
    int sys_exit = WIFEXITED(sys_rc) ? WEXITSTATUS(sys_rc) : -1;

    /* 2. Documented argv-based replacement: posix_spawn directly to executable without /bin/sh. */
    pid_t pid = -1;
    char *const argv[] = {"/bin/hako", "--version", NULL};
    int spawn_err = posix_spawn(&pid, "/bin/hako", NULL, NULL, argv, environ);
    int spawn_exit = -1;
    if (spawn_err == 0) {
        int st = 0;
        if (waitpid(pid, &st, 0) > 0 && WIFEXITED(st)) {
            spawn_exit = WEXITSTATUS(st);
        }
    }

    printf("system_exit=%d\n", sys_exit);
    printf("posix_spawn_exit=%d\n", spawn_exit);
    fflush(stdout);
    return (sys_exit == 127 && spawn_exit == 0) ? 0 : 1;
}

static int print_checks(void) {
    const char *greeting = getenv("FIXTURE_GREETING");
    if (!greeting || !greeting[0]) greeting = "unset";

    char cwd[512];
    if (!getcwd(cwd, sizeof(cwd))) snprintf(cwd, sizeof(cwd), "unknown");

    char sodium_vsn[64];
    bool sodium_ok = probe_libsodium(sodium_vsn, sizeof(sodium_vsn));

    const char *ssl_cert = getenv("SSL_CERT_FILE");
    bool cacerts_ok = ssl_cert && ssl_cert[0] && access(ssl_cert, R_OK) == 0;

    const char *tzdir = getenv("TZDIR");
    char tz_utc[512];
    bool tz_ok = false;
    if (tzdir && tzdir[0]) {
        snprintf(tz_utc, sizeof(tz_utc), "%s/UTC", tzdir);
        tz_ok = access(tz_utc, R_OK) == 0;
    }

    bool nss_ok = access("/etc/nsswitch.conf", R_OK) == 0;
    bool dns_ok = false;
    bool tls_ok = false;
    check_dns_and_tls(&dns_ok, &tls_ok);

    printf("greeting=%s\n", greeting);
    printf("workdir=%s\n", cwd);
    printf("libsodium_loaded=%s\n", sodium_ok ? "true" : "false");
    printf("libsodium_version=%s\n", sodium_vsn);
    printf("cacerts_present=%s\n", cacerts_ok ? "true" : "false");
    printf("tzdata_present=%s\n", tz_ok ? "true" : "false");
    printf("nsswitch_present=%s\n", nss_ok ? "true" : "false");
    printf("dns_ok=%s\n", dns_ok ? "true" : "false");
    printf("tls_ok=%s\n", tls_ok ? "true" : "false");
    fflush(stdout);
    return 0;
}

static void handle_http_client(int client_fd) {
    char req[1024];
    ssize_t n = recv(client_fd, req, sizeof(req) - 1, 0);
    if (n <= 0) {
        return;
    }
    req[n] = '\0';

    if (strncmp(req, "GET /health ", 12) == 0) {
        const char *greeting = getenv("FIXTURE_GREETING");
        if (!greeting || !greeting[0]) greeting = "unset";
        char greeting_esc[256];
        json_escape(greeting, greeting_esc, sizeof(greeting_esc));

        char cwd[512];
        if (!getcwd(cwd, sizeof(cwd))) snprintf(cwd, sizeof(cwd), "unknown");
        char cwd_esc[512];
        json_escape(cwd, cwd_esc, sizeof(cwd_esc));

        char marker[256];
        read_marker(marker, sizeof(marker));
        char marker_esc[256];
        json_escape(marker, marker_esc, sizeof(marker_esc));

        char sodium_vsn[64];
        bool sodium_ok = probe_libsodium(sodium_vsn, sizeof(sodium_vsn));
        char sodium_esc[64];
        json_escape(sodium_vsn, sodium_esc, sizeof(sodium_esc));

        const char *ssl_cert = getenv("SSL_CERT_FILE");
        bool cacerts_ok = ssl_cert && ssl_cert[0] && access(ssl_cert, R_OK) == 0;

        const char *tzdir = getenv("TZDIR");
        char tz_utc[512];
        bool tz_ok = false;
        if (tzdir && tzdir[0]) {
            snprintf(tz_utc, sizeof(tz_utc), "%s/UTC", tzdir);
            tz_ok = access(tz_utc, R_OK) == 0;
        }
        bool nss_ok = access("/etc/nsswitch.conf", R_OK) == 0;

        bool dns_ok = false;
        bool tls_ok = false;
        check_dns_and_tls(&dns_ok, &tls_ok);

        char body[2048];
        int body_len = snprintf(
            body, sizeof(body),
            "{\"status\":\"ok\",\"greeting\":\"%s\",\"workdir\":\"%s\","
            "\"pre_start_marker\":\"%s\",\"sighup_count\":%d,"
            "\"sigusr1_count\":%d,\"sigusr2_count\":%d,"
            "\"libsodium_loaded\":%s,\"libsodium_version\":\"%s\","
            "\"cacerts_present\":%s,\"tzdata_present\":%s,"
            "\"nsswitch_present\":%s,\"dns_ok\":%s,\"tls_ok\":%s}",
            greeting_esc, cwd_esc, marker_esc,
            (int)g_sighup_count, (int)g_sigusr1_count, (int)g_sigusr2_count,
            sodium_ok ? "true" : "false", sodium_esc,
            cacerts_ok ? "true" : "false", tz_ok ? "true" : "false",
            nss_ok ? "true" : "false", dns_ok ? "true" : "false",
            tls_ok ? "true" : "false"
        );

        char resp[2560];
        int resp_len = snprintf(
            resp, sizeof(resp),
            "HTTP/1.1 200 OK\r\n"
            "Content-Type: application/json\r\n"
            "Content-Length: %d\r\n"
            "Connection: close\r\n\r\n%s",
            body_len, body
        );
        (void)send(client_fd, resp, (size_t)resp_len, 0);
    } else if (strncmp(req, "GET /unhealthy ", 15) == 0) {
        const char *resp =
            "HTTP/1.1 500 Internal Server Error\r\n"
            "Content-Type: text/plain\r\n"
            "Content-Length: 10\r\n"
            "Connection: close\r\n\r\nunhealthy\n";
        (void)send(client_fd, resp, strlen(resp), 0);
    } else {
        const char *resp =
            "HTTP/1.1 404 Not Found\r\n"
            "Content-Type: text/plain\r\n"
            "Content-Length: 10\r\n"
            "Connection: close\r\n\r\nnot found\n";
        (void)send(client_fd, resp, strlen(resp), 0);
    }
}

int main(int argc, char **argv) {
    if (argc >= 2 && strcmp(argv[1], "--print-checks") == 0) {
        return print_checks();
    }
    if (argc >= 2 && strcmp(argv[1], "--shell-probe") == 0) {
        return run_shell_probe();
    }
    if (argc == 5 && strcmp(argv[1], "--tls-echo-server") == 0) {
        return run_tls_echo_server(atoi(argv[2]), argv[3], argv[4]);
    }

    int port = 8080;
    const char *port_env = getenv("PORT");
    if (port_env && port_env[0]) {
        port = atoi(port_env);
    }
    for (int i = 1; i + 1 < argc; i++) {
        if (strcmp(argv[i], "--port") == 0) {
            port = atoi(argv[i + 1]);
            i++;
        }
    }

    install_signal_handlers();

    int listen_fd = socket(AF_INET, SOCK_STREAM, 0);
    if (listen_fd < 0) {
        perror("socket");
        return 1;
    }
    int opt = 1;
    setsockopt(listen_fd, SOL_SOCKET, SO_REUSEADDR, &opt, sizeof(opt));

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_ANY);
    addr.sin_port = htons((uint16_t)port);

    if (bind(listen_fd, (struct sockaddr *)&addr, sizeof(addr)) != 0 ||
        listen(listen_fd, 32) != 0) {
        perror("bind/listen");
        close(listen_fd);
        return 1;
    }

    printf("fixture_exec listening on port %d\n", port);
    fflush(stdout);

    while (!g_stop) {
        int client_fd = accept(listen_fd, NULL, NULL);
        if (client_fd < 0) {
            if (errno == EINTR) {
                continue;
            }
            break;
        }
        handle_http_client(client_fd);
        close(client_fd);
    }

    printf("fixture_exec shutting down gracefully\n");
    fflush(stdout);
    close(listen_fd);
    return 0;
}
