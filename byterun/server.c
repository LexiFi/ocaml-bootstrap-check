/* The fork server, and its client: see server.h. */

#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

#include "server.h"

extern char **environ;

/* -- Sending and receiving ----------------------------------------------- */

static void put_u32(unsigned char *b, unsigned long n)
{
  b[0] = n >> 24; b[1] = n >> 16; b[2] = n >> 8; b[3] = n;
}

static unsigned long get_u32(const unsigned char *b)
{
  return ((unsigned long) b[0] << 24) | (b[1] << 16) | (b[2] << 8) | b[3];
}

/* Read exactly `length` bytes; 0 on end of file or error. */
static int read_all(int fd, void *buffer, size_t length)
{
  char *p = buffer;
  while (length > 0) {
    ssize_t r = read(fd, p, length);
    if (r < 0 && errno == EINTR) continue;
    if (r <= 0) return 0;
    p += r;
    length -= r;
  }
  return 1;
}

static int write_all(int fd, const void *buffer, size_t length)
{
  const char *p = buffer;
  while (length > 0) {
    ssize_t w = write(fd, p, length);
    if (w < 0 && errno == EINTR) continue;
    if (w <= 0) return 0;
    p += w;
    length -= w;
  }
  return 1;
}

/* Send the bytes, with the file descriptors fds[0..2] (on the first
   part). */
static int send_with_fds(int sock, const char *data, size_t length,
                         int fds[3])
{
  struct iovec iov = { (void *) data, length };
  union { char buffer[CMSG_SPACE(3 * sizeof(int))]; struct cmsghdr a; } c;
  struct msghdr msg;
  memset(&msg, 0, sizeof msg);
  memset(&c, 0, sizeof c);
  msg.msg_iov = &iov;
  msg.msg_iovlen = 1;
  msg.msg_control = c.buffer;
  msg.msg_controllen = sizeof c.buffer;
  struct cmsghdr *cmsg = CMSG_FIRSTHDR(&msg);
  cmsg->cmsg_level = SOL_SOCKET;
  cmsg->cmsg_type = SCM_RIGHTS;
  cmsg->cmsg_len = CMSG_LEN(3 * sizeof(int));
  memcpy(CMSG_DATA(cmsg), fds, 3 * sizeof(int));
  ssize_t sent;
  do sent = sendmsg(sock, &msg, 0); while (sent < 0 && errno == EINTR);
  if (sent < 0) return 0;
  return write_all(sock, data + sent, length - sent);
}

/* A request (see server.h): its strings (in a buffer of `*length` bytes)
   and the 3 file descriptors. NULL if the client closed the connection
   at once (a client checking that we are up), or on an error. */
static char *receive(int sock, size_t *length, int fds[3])
{
  unsigned char header[4];
  struct iovec iov = { header, sizeof header };
  union { char buffer[CMSG_SPACE(3 * sizeof(int))]; struct cmsghdr a; } c;
  struct msghdr msg;
  memset(&msg, 0, sizeof msg);
  msg.msg_iov = &iov;
  msg.msg_iovlen = 1;
  msg.msg_control = c.buffer;
  msg.msg_controllen = sizeof c.buffer;
  ssize_t r;
  do r = recvmsg(sock, &msg, MSG_WAITALL); while (r < 0 && errno == EINTR);
  if (r <= 0) return NULL;
  struct cmsghdr *cmsg = CMSG_FIRSTHDR(&msg);
  if (r != sizeof header || cmsg == NULL || cmsg->cmsg_type != SCM_RIGHTS
      || cmsg->cmsg_len != CMSG_LEN(3 * sizeof(int)))
    return NULL;
  memcpy(fds, CMSG_DATA(cmsg), 3 * sizeof(int));
  *length = get_u32(header);
  char *data = xmalloc(*length + 1);
  if (!read_all(sock, data, *length)) return NULL;
  data[*length] = '\0';
  return data;
}

/* -- The server ------------------------------------------------------------ */

/* The status of a finished process, as the shell gives it. */
static int exit_status(int status)
{
  if (WIFEXITED(status)) return WEXITSTATUS(status);
  if (WIFSIGNALED(status)) return 128 + WTERMSIG(status);
  return 3;
}

/* In the process that runs the request: set it up, run the rest of the
   program, exit. */
static void run_request(char *data, size_t length, int fds[3],
                        struct program *p, const char *name)
{
  for (int i = 0; i < 3; i++) {
    dup2(fds[i], i);
    close(fds[i]);
  }
  /* the strings, in order */
  char *end = data + length;
  char *cwd = data;
  char *argv0 = cwd + strlen(cwd) + 1;
  char *count = argv0 + strlen(argv0) + 1;
  char *s = count + strlen(count) + 1;
  int n_args = atoi(count);
  char **argv = xmalloc((n_args + 2) * sizeof(char *));
  argv[0] = argv0[0] != '\0' ? argv0 : (char *) name;
  for (int i = 0; i < n_args; i++) {
    argv[i + 1] = s;
    s += strlen(s) + 1;
  }
  argv[n_args + 1] = NULL;
  clearenv();
  while (s < end) {
    putenv(s);
    s += strlen(s) + 1;
  }
  if (chdir(cwd) != 0) {
    fprintf(stderr, "byterun server: cannot change directory to %s\n", cwd);
    exit(3);
  }
  set_argv(argv);
  exit(execute(p, p->n + 1));
}

/* In a child of the server: handle the connection of a client. The
   program runs in a child of its own, so that its exit status (from
   Stdlib.exit, which ends the process, or a crash) can be sent back. */
static int handle(int conn, struct program *p, const char *name)
{
  int fds[3];
  size_t length;
  char *data = receive(conn, &length, fds);
  if (data == NULL) return 0;
  pid_t pid = runtime_fork();
  if (pid == 0) {
    close(conn);
    run_request(data, length, fds, p, name);
  }
  for (int i = 0; i < 3; i++) close(fds[i]);
  int status = 3;
  if (pid > 0) {
    int s;
    while (waitpid(pid, &s, 0) < 0 && errno == EINTR) {}
    status = exit_status(s);
  }
  unsigned char reply[4];
  put_u32(reply, (unsigned long) status);
  write_all(conn, reply, sizeof reply);
  return status;
}

/* Wait for the children that have finished (not with SIGCHLD ignored:
   children would inherit that, and then could not wait for their own
   children, e.g. in Sys.command). */
static void reap(void)
{
  while (waitpid(-1, NULL, WNOHANG) > 0) {}
}

int serve(const char *path, struct program *p, const char *name)
{
  int status = execute(p, p->n - 1);
  if (status != 0) return status;

  struct sockaddr_un address;
  memset(&address, 0, sizeof address);
  address.sun_family = AF_UNIX;
  if (strlen(path) >= sizeof address.sun_path)
    fatal("the socket path is too long: %s", path);
  strcpy(address.sun_path, path);
  unlink(path);
  int listener = socket(AF_UNIX, SOCK_STREAM, 0);
  if (listener < 0
      || bind(listener, (struct sockaddr *) &address, sizeof address) != 0
      || listen(listener, 64) != 0)
    fatal("cannot listen on %s: %s", path, strerror(errno));
  fprintf(stderr, "byterun: serving %s on %s\n", p->paths[p->n - 1], path);
  fflush(stderr);
  for (;;) {
    int conn = accept(listener, NULL, NULL);
    if (conn < 0) {
      if (errno == EINTR) continue;
      fatal("accept: %s", strerror(errno));
    }
    reap();
    pid_t pid = runtime_fork();
    if (pid == 0) {
      close(listener);
      exit(handle(conn, p, name));
    }
    close(conn);
  }
}

/* -- The client -------------------------------------------------------------- */

/* Append the string s (with its NUL) to the buffer. */
static void add(char **buffer, size_t *length, size_t *size, const char *s)
{
  size_t n = strlen(s) + 1;
  while (*length + n > *size) {
    *size *= 2;
    *buffer = realloc(*buffer, *size);
    if (*buffer == NULL) fatal("out of memory");
  }
  memcpy(*buffer + *length, s, n);
  *length += n;
}

int client(int argc, char **argv)
{
  if (argc < 1) {
    fprintf(stderr, "usage: byterun --client SOCKET [--argv0 NAME] "
            "[ARG...]\n");
    return 2;
  }
  const char *path = argv[0];
  const char *argv0 = "";
  int first = 1;
  if (argc >= 3 && strcmp(argv[1], "--argv0") == 0) {
    argv0 = argv[2];
    first = 3;
  }
  char cwd[4096];
  if (getcwd(cwd, sizeof cwd) == NULL) {
    perror("byterun client: getcwd");
    return 2;
  }
  /* the request, after 4 bytes for its length */
  size_t size = 4096, length = 4;
  char *buffer = heap_alloc(size);   /* (grown with realloc) */
  char count[32];
  snprintf(count, sizeof count, "%d", argc - first);
  add(&buffer, &length, &size, cwd);
  add(&buffer, &length, &size, argv0);
  add(&buffer, &length, &size, count);
  for (int i = first; i < argc; i++) add(&buffer, &length, &size, argv[i]);
  for (char **e = environ; *e != NULL; e++) add(&buffer, &length, &size, *e);
  put_u32((unsigned char *) buffer, length - 4);

  struct sockaddr_un address;
  memset(&address, 0, sizeof address);
  address.sun_family = AF_UNIX;
  if (strlen(path) >= sizeof address.sun_path) {
    fprintf(stderr, "byterun client: the socket path is too long\n");
    return 2;
  }
  strcpy(address.sun_path, path);
  int sock = socket(AF_UNIX, SOCK_STREAM, 0);
  if (sock < 0
      || connect(sock, (struct sockaddr *) &address, sizeof address) != 0) {
    fprintf(stderr, "byterun client: cannot connect to %s: %s\n", path,
            strerror(errno));
    return 2;
  }
  int fds[3] = { 0, 1, 2 };
  unsigned char reply[4];
  if (!send_with_fds(sock, buffer, length, fds)
      || !read_all(sock, reply, sizeof reply)) {
    fprintf(stderr, "byterun client: the server closed the connection\n");
    return 2;
  }
  return (int) get_u32(reply);
}
