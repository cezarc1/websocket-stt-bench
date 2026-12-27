#define _GNU_SOURCE
#include <errno.h>
#include <stdint.h>
#include <string.h>
#include <sys/epoll.h>
#include <unistd.h>

#include <caml/alloc.h>
#include <caml/fail.h>
#include <caml/memory.h>
#include <caml/mlvalues.h>
#include <caml/threads.h>
#include <caml/unixsupport.h>

CAMLprim value stt_epoll_create1(value flags_v) {
  int fd = epoll_create1(Int_val(flags_v));
  if (fd < 0) caml_uerror("epoll_create1", Nothing);
  return Val_int(fd);
}

CAMLprim value stt_epoll_ctl(value epfd_v, value op_v, value fd_v, value events_v, value token_v) {
  struct epoll_event ev;
  memset(&ev, 0, sizeof(ev));
  ev.events = (uint32_t)Int_val(events_v);
  ev.data.u64 = (uint64_t)Int_val(token_v);
  int rc = epoll_ctl(Int_val(epfd_v), Int_val(op_v), Int_val(fd_v), &ev);
  if (rc < 0) {
    caml_uerror("epoll_ctl", Nothing);
  }
  return Val_unit;
}

static int stt_epoll_wait_raw(int epfd, int maxevents, int timeout, struct epoll_event *events) {
  int n;
  caml_release_runtime_system();
  do {
    n = epoll_wait(epfd, events, maxevents, timeout);
  } while (n < 0 && errno == EINTR);
  caml_acquire_runtime_system();
  return n;
}

CAMLprim value stt_epoll_wait_into(value epfd_v, value maxevents_v, value timeout_v, value out_v) {
  CAMLparam4(epfd_v, maxevents_v, timeout_v, out_v);
  int maxevents = Int_val(maxevents_v);
  if (maxevents <= 0) caml_invalid_argument("stt_epoll_wait_into: maxevents <= 0");
  if (Wosize_val(out_v) < (mlsize_t)(maxevents * 2)) {
    caml_invalid_argument("stt_epoll_wait_into: output array too small");
  }
  struct epoll_event events[maxevents];
  int n = stt_epoll_wait_raw(Int_val(epfd_v), maxevents, Int_val(timeout_v), events);
  if (n < 0) caml_uerror("epoll_wait", Nothing);
  for (int i = 0; i < n; i++) {
    Store_field(out_v, i * 2, Val_int((int)events[i].data.u64));
    Store_field(out_v, i * 2 + 1, Val_int((int)events[i].events));
  }
  CAMLreturn(Val_int(n));
}
