# Runs inside a debug container that shares the server container's process
# namespace (see profile_server.sh); $1 is the start of the server's process name. Phase 1 only records, so the profiler takes
# almost none of the pod's CPU quota while the first attempt is measured; the
# reports and the syscall counts come after it. Installing perf does take quota
# (a second attempt on this pod failed its gates while a package install ran),
# so the driver holds the load back with --settle-secs until it is done.
set -u
trap '' TERM
ts() { date -u +%H:%M:%S; }
PID=""
for d in /proc/[0-9]*; do
  case "$(cat "$d/comm" 2>/dev/null)" in "$1"*) PID=${d#/proc/}; break;; esac
done
[ -n "$PID" ] || { echo "### no process named $1*"; exit 1; }
echo "### attach $(ts) uid=$(id -u) target=$(cat /proc/$PID/comm) pid=$PID threads=$(ls /proc/$PID/task | wc -l)"
apt-get update -qq >/dev/null 2>&1
DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends linux-perf >/dev/null 2>&1
P=$(command -v perf || ls /usr/bin/perf_* 2>/dev/null | head -1)
[ -x "$P" ] || { echo "### no perf binary"; exit 1; }
mount -t tracefs tracefs /sys/kernel/tracing 2>/dev/null
echo "### perf-ready $(ts) $($P --version) kernel=$(uname -r)"
i=0
while [ $i -lt 14 ]; do i=$((i+1))
  echo "### record $i start $(ts)"
  $P record -e cpu-clock -F 999 -g -o /tmp/p$i.data -p $PID -- sleep 10 >/dev/null 2>&1
  echo "### record $i end $(ts) bytes=$(stat -c %s /tmp/p$i.data 2>/dev/null)"
done
i=0
while [ $i -lt 14 ]; do i=$((i+1))
  echo "### report $i self"
  $P report -i /tmp/p$i.data --stdio --no-children -g none --sort dso,sym --percent-limit 0.2 2>/dev/null | grep -E '^# (Samples|Event count)|%'
  echo "### report $i inclusive"
  $P report -i /tmp/p$i.data --stdio --children -g none --sort sym 2>/dev/null | grep -E 'sys_|do_syscall_64' | head -40
  echo "### report $i threads"
  $P report -i /tmp/p$i.data --stdio --no-children -g none --sort comm 2>/dev/null | grep '%'
done
echo "### report 4 self-symfs"
$P report -i /tmp/p4.data --stdio --no-children -g none --sort dso,sym --percent-limit 0.2 --symfs /proc/$PID/root --kallsyms /proc/kallsyms 2>/dev/null | grep '%' | head -60
echo "### reports done $(ts)"
j=0
while [ $j -lt 24 ]; do j=$((j+1))
  echo "### stat $j start $(ts)"
  $P stat -e task-clock,context-switches,cpu-migrations,page-faults -p $PID -- sleep 5 2>&1 | grep -E 'task-clock|context-switches|migrations|faults|elapsed'
  echo "### syscalls $j start $(ts)"
  $P stat -e 'syscalls:sys_enter_*' -p $PID -- sleep 5 2>&1 | awk '$1 ~ /^[0-9,]+$/ && $1 != "0"'
done
echo "### done $(ts)"
