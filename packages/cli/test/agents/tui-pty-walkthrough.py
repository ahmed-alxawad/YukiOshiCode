# Drives the YukiOshi Code terminal interface in a pseudo-terminal, with the real agent backend and the fake agent.
# Used by tui-pty.test.ts, one part per call. Arguments: cli folder, project folder, temporary root, part name.
# Prints a PASS or FAIL line per step (with the seconds since the start) and exits 0 when the part passes. A failing step
# prints the screen as the terminal shows it. Waits read that screen (a small screen model below, because the interface
# draws only the cells that changed) or files that the backend and the fake write, each with a generous limit.
import codecs, json, os, pty, re, select, signal, subprocess, sys, time, fcntl, termios, struct

STARTED = time.time()
LIMIT = 40  # seconds for one wait; a step that takes longer has failed
ROWS, COLS = 50, 160
cli, project, root, part = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
DATA = os.path.join(root, 'xdg', 'data', 'yukioshi', 'agents')
JOBS = os.path.join(DATA, 'jobs')
ANSWERS = os.path.join(project, 'answers.log')
env = dict(os.environ)
env['BUN_OPTIONS'] = '--preload ' + os.environ['YUKIOSHI_TUI_PRELOAD']
tuis = []

CSI = re.compile(r'\x1b\[([0-9;?<=>]*)([ -/]*)([@-~])')
OSC = re.compile(r'\x1b\][^\x07\x1b]*(\x07|\x1b\\)')


class Screen:
    """A small terminal screen: the text as a terminal shows it, not the bytes it was sent.

    The interface draws only the cells that changed, so the bytes do not hold every word of a new dialog (a letter
    the old screen already had is not sent again). Waits therefore read this grid. It handles the cursor moves,
    erases and line feeds that the interface uses; colours and other modes are ignored."""

    def __init__(self):
        self.rows = [[' '] * COLS for _ in range(ROWS)]
        self.r = self.c = 0
        self.saved = (0, 0)
        self.pending = ''

    def feed(self, data):
        s = self.pending + data
        self.pending = ''
        i, n = 0, len(s)
        while i < n:
            ch = s[i]
            if ch == '\x1b':
                if i + 1 >= n:
                    self.pending = s[i:]
                    break
                kind = s[i + 1]
                if kind == '[':
                    m = CSI.match(s, i)
                    if not m:
                        self.pending = s[i:]
                        break
                    self.csi(m.group(1), m.group(3))
                    i = m.end()
                elif kind == ']':
                    m = OSC.match(s, i)
                    if not m:
                        self.pending = s[i:]
                        break
                    i = m.end()
                elif kind in 'PX^_':
                    # DCS, SOS, PM and APC strings end with ESC and a backslash, and carry no text.
                    end = s.find('\x1b\\', i + 2)
                    if end < 0:
                        self.pending = s[i:]
                        break
                    i = end + 2
                else:
                    if kind == '7':
                        self.saved = (self.r, self.c)
                    elif kind == '8':
                        self.r, self.c = self.saved
                    i += 2
                continue
            if ch == '\r':
                self.c = 0
            elif ch == '\n':
                self.newline()
            elif ch == '\b':
                self.c = max(0, self.c - 1)
            elif ch == '\t':
                self.c = min(COLS - 1, (self.c // 8 + 1) * 8)
            elif ch >= ' ':
                if self.c >= COLS:
                    self.c = 0
                    self.newline()
                self.rows[self.r][self.c] = ch
                self.c += 1
            i += 1

    def newline(self):
        if self.r == ROWS - 1:
            self.rows.pop(0)
            self.rows.append([' '] * COLS)
        else:
            self.r += 1

    def csi(self, params, final):
        private = params[:1] in '?<=>'
        digits = params.lstrip('?<=>')
        nums = [int(x) if x.isdigit() else 0 for x in digits.split(';')] if digits else []

        def arg(k, default):
            return nums[k] if k < len(nums) and nums[k] else default

        if private:
            return
        row = self.rows[self.r]
        if final in 'Hf':
            self.r = min(ROWS - 1, arg(0, 1) - 1)
            self.c = min(COLS - 1, arg(1, 1) - 1)
        elif final == 'A':
            self.r = max(0, self.r - arg(0, 1))
        elif final == 'B':
            self.r = min(ROWS - 1, self.r + arg(0, 1))
        elif final == 'C':
            self.c = min(COLS - 1, self.c + arg(0, 1))
        elif final == 'D':
            self.c = max(0, self.c - arg(0, 1))
        elif final == 'G':
            self.c = min(COLS - 1, arg(0, 1) - 1)
        elif final == 'd':
            self.r = min(ROWS - 1, arg(0, 1) - 1)
        elif final == 'K':
            mode = nums[0] if nums else 0
            lo, hi = (self.c, COLS) if mode == 0 else (0, self.c + 1) if mode == 1 else (0, COLS)
            for x in range(lo, hi):
                row[x] = ' '
        elif final == 'J':
            mode = nums[0] if nums else 0
            if mode in (2, 3):
                self.rows = [[' '] * COLS for _ in range(ROWS)]
            elif mode == 0:
                self.csi('', 'K')
                for rr in range(self.r + 1, ROWS):
                    self.rows[rr] = [' '] * COLS
            else:
                for rr in range(0, self.r):
                    self.rows[rr] = [' '] * COLS
                self.csi('1', 'K')
        elif final == 'X':
            for x in range(self.c, min(COLS, self.c + arg(0, 1))):
                row[x] = ' '
        elif final == 'P':
            k = arg(0, 1)
            row[self.c:] = row[self.c + k:] + [' '] * k
        elif final == '@':
            k = arg(0, 1)
            row[self.c:] = [' '] * k + row[self.c:COLS - k]

    def text(self):
        return '\n'.join(''.join(row).rstrip() for row in self.rows).rstrip('\n')


class Term:
    def __init__(self):
        self.screen = Screen()
        self.decoder = codecs.getincrementaldecoder('utf-8')(errors='replace')
        self.exited = False
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir(cli)
            os.execvpe('bun', ['bun', 'src/index.ts', project], env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack('HHHH', ROWS, COLS, 0, 0))
        tuis.append(self)

    def pump(self, secs=0.2):
        if self.exited:
            time.sleep(secs)
            return
        end = time.time() + secs
        while time.time() < end and not self.exited:
            if select.select([self.fd], [], [], 0.05)[0]:
                try:
                    data = os.read(self.fd, 65536)
                except OSError:
                    data = b''
                if not data:
                    self.reap()
                    return
                self.screen.feed(self.decoder.decode(data))

    def reap(self):
        if not self.exited and os.waitpid(self.pid, os.WNOHANG)[0] == self.pid:
            self.exited = True

    def expect(self, text, limit=LIMIT):
        # True once the rendered screen shows the text. Whitespace runs count as one space, and rows are read as one
        # line, so a phrase is found only when it is whole on the screen ("Agent jobs" is not "Agent job started").
        end = time.time() + limit
        while time.time() < end and not on_screen(self.screen, text):
            self.pump(0.2)
        return on_screen(self.screen, text)

    def settle(self, quiet=0.3):
        # True once the screen has stopped changing for a moment, e.g. after a filter has been typed.
        end = time.time() + LIMIT
        last, since = self.screen.text(), time.time()
        while time.time() < end:
            self.pump(0.1)
            now = self.screen.text()
            if now != last:
                last, since = now, time.time()
            elif time.time() - since >= quiet:
                return True
        return False

    def send(self, s):
        os.write(self.fd, s.encode())


def until(pred, limit=LIMIT):
    end = time.time() + limit
    while time.time() < end:
        if pred():
            return True
        for t in tuis:
            t.pump(0.2)
    return bool(pred())


def on_screen(screen, text):
    return ' '.join(text.split()) in ' '.join(screen.text().split())


def step(name, ok, t=None):
    print(('PASS ' if ok else 'FAIL ') + name + ' [%.1fs]' % (time.time() - STARTED), flush=True)
    if not ok:
        if t is not None:
            open(os.path.join(root, 'screen.txt'), 'w').write(t.screen.text())
            print(t.screen.text(), flush=True)
        print(subprocess.run(['sh', '-c', f"ps -eo pid,args | grep -F '{root}' | grep -v grep | cut -c1-220"],
                             capture_output=True, text=True).stdout, flush=True)
        if os.path.isdir(JOBS):
            for job in sorted(os.listdir(JOBS)):
                print(job, [e.get('type') + ':' + str(e.get('state', e.get('text', ''))) for e in events(job)][-8:], flush=True)
        sys.exit(1)


def type_text(t, text):
    # Types text, then waits until the screen shows it and has settled: the next key must not reach the interface
    # before the text is in its input (a completion popup would take an Enter that comes too soon).
    t.send(text)
    return t.expect(text) and t.settle()


def press(t, key, shows, limit=LIMIT):
    # Presses a key and waits for the screen text that it brings.
    t.send(key)
    return t.expect(shows, limit)


def start_tui():
    t = Term()
    ok = t.expect('Ask anything', 90)
    return t, ok


def events(job):
    path = os.path.join(JOBS, job, 'events.jsonl')
    out = []
    if os.path.exists(path):
        for line in open(path):
            try:
                out.append(json.loads(line))
            except ValueError:
                pass  # a line still being written
    return out


def last_state(job):
    states = [e['state'] for e in events(job) if e.get('type') == 'state']
    return states[-1] if states else None


def count(job, kind):
    return sum(1 for e in events(job) if e.get('type') == kind)


def job_folders():
    return set(os.listdir(JOBS)) if os.path.isdir(JOBS) else set()


def start_job(t, prompt):
    # The job is the folder the backend makes for it, so the job is found by its id, never by its place in a list.
    before = job_folders()
    step('the prompt is typed', type_text(t, prompt), t)
    t.send('\r')
    until(lambda: bool(job_folders() - before))
    new = sorted(job_folders() - before)
    return new[0] if new else ''


def answers():
    return open(ANSWERS).read() if os.path.exists(ANSWERS) else ''


def pick_job(t, job, action, option, shows):
    # %jobs, then the job in the list (see choose_job).
    step('the command is typed', type_text(t, '%jobs'), t)
    step('the jobs list opens', press(t, '\r', 'Agent jobs'), t)
    return choose_job(t, job, action, option, shows)


def choose_job(t, job, action, option, shows):
    # The job by its id typed into the list's filter, then the action typed into the job's menu. Enter comes only
    # once the filtered option is on the screen, or Enter would take the first option of the unfiltered list.
    step('the id is typed into the filter', type_text(t, job), t)
    step('the job menu opens', press(t, '\r', 'Read the result'), t)
    return choose(t, action, option, shows)


def choose(t, text, option, shows):
    t.send(text)
    step('the filter has settled', t.settle(), t)
    return press(t, '\r', shows)


def answer(t, job, choice):
    step('the requests open', pick_job(t, job, 'Answer', 'Answer the request', 'Requests waiting for an answer'), t)
    step('the full request is shown before the choices', press(t, '\r', 'Action: command'), t)
    step('the command is on the screen', press(t, '', 'rm -rf build'), t)
    step('the choices of the request open', press(t, '\r', 'Allow once'), t)
    t.send(choice)
    step('the filter has settled', t.settle(), t)
    t.send('\r')


def quit_tui(t):
    step('the exit command is typed', type_text(t, '/exit'), t)
    t.send('\r')
    return until(lambda: t.exited, 30)


def backend_alive():
    return subprocess.run(['pgrep', '-f', DATA], capture_output=True).returncode == 0


def resume_running():
    # The job's own terminal runs the fake agent with --resume, from the temporary root's bin folder.
    for p in os.listdir('/proc'):
        if not p.isdigit():
            continue
        try:
            args = open(f'/proc/{p}/cmdline', 'rb').read().decode('utf-8', 'replace').split('\0')
        except OSError:
            continue
        # The agent is started with --resume=<session>.
        if any(a.startswith('--resume') for a in args) and any(a.startswith(os.path.join(root, 'bin')) for a in args):
            return True
    return False


def run_in_terminal(args):
    # Runs the CLI with a terminal on its input and output. `jobs unpause` is refused without one, by design: only the
    # user at a terminal may start background agents again.
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(project)
        os.execvpe('bun', ['bun', os.path.join(cli, 'src', 'index.ts')] + args, env)
    out = b''
    while True:
        try:
            data = os.read(fd, 65536)
        except OSError:
            break
        if not data:
            break
        out += data
    _, status = os.waitpid(pid, 0)
    return os.waitstatus_to_exitcode(status), out.decode('utf-8', 'replace')


if part == 'allow':
    t, ok = start_tui()
    step('TUI starts with the prompt', ok, t)
    job = start_job(t, '%claude {"permission": "rm -rf build"}')
    step('the permission job starts and waits', until(lambda: last_state(job) == 'waiting'), t)
    answer(t, job, 'Allow once')
    step('the fake agent got "permission allow"', until(lambda: 'permission allow' in answers()), t)

elif part == 'deny':
    t, ok = start_tui()
    step('TUI starts with the prompt', ok, t)
    job = start_job(t, '%claude {"permission": "rm -rf build"}')
    step('the permission job starts and waits', until(lambda: last_state(job) == 'waiting'), t)
    answer(t, job, 'Deny')
    step('the fake agent got "permission deny"', until(lambda: 'permission deny' in answers()), t)

elif part == 'message':
    t, ok = start_tui()
    step('TUI starts with the prompt', ok, t)
    job = start_job(t, '%claude fix the failing test')
    step('the job answers its first message and is idle', until(lambda: last_state(job) == 'idle'), t)
    step('the message prompt opens', pick_job(t, job, 'Send a message', 'Send a message', 'Message to job'), t)
    step('the message is typed', type_text(t, 'a second message'), t)
    t.send('\r')
    step('the job answers the second message', until(lambda: count(job, 'turn_end') == 2 and last_state(job) == 'idle'), t)
    step('the fake agent answered twice', until(lambda: answers().count('"done"') == 2), t)

elif part == 'stop':
    t, ok = start_tui()
    step('TUI starts with the prompt', ok, t)
    job = start_job(t, '%claude {"hang": true}')
    step('the job is working', until(lambda: last_state(job) == 'working'), t)
    step('the stop question opens', pick_job(t, job, 'Stop the', 'Stop the job', 'Stop this job?'), t)
    t.send('\r')
    step('the job is stopped', until(lambda: last_state(job) == 'stopped'), t)

elif part == 'quit':
    t, ok = start_tui()
    step('TUI starts with the prompt', ok, t)
    job = start_job(t, '%claude {"hang": true}')
    step('the job is working', until(lambda: last_state(job) == 'working'), t)
    step('the TUI quits', quit_tui(t), t)
    step('the job is still running after the TUI quit', last_state(job) == 'working' and backend_alive())

elif part == 'restart':
    t, ok = start_tui()
    step('TUI starts with the prompt', ok, t)
    job = start_job(t, '%claude {"hang": true}')
    step('the job is working', until(lambda: last_state(job) == 'working'), t)
    step('the TUI quits', quit_tui(t), t)
    t, ok = start_tui()
    step('the TUI starts again with the prompt', ok, t)
    step('the command is typed', type_text(t, '%jobs'), t)
    step('the job is listed again', press(t, '\r', job), t)
    step('the stop question opens', choose_job(t, job, 'Stop the', 'Stop the job', 'Stop this job?'), t)
    t.send('\r')
    step('the restarted TUI stops the job it found', until(lambda: last_state(job) == 'stopped'), t)

elif part == 'takeover':
    t, ok = start_tui()
    step('TUI starts with the prompt', ok, t)
    job = start_job(t, '%claude fix the failing test')
    step('the job is idle', until(lambda: last_state(job) == 'idle'), t)
    step('the open question opens', pick_job(t, job, 'Open in', 'Open in its own terminal', 'Stop the job and open it?'), t)
    t.send('\r')
    step('the job terminal takes the screen', until(resume_running), t)
    t.send('\x04')  # end of input: the fake agent exits and the TUI comes back
    step('the job terminal ends', until(lambda: not resume_running()), t)
    step('the TUI comes back with its screen', t.expect('Ask anything') and t.settle(), t)
    step('the TUI still works after the return', type_text(t, '%jobs') and press(t, '\r', 'Agent jobs'), t)

elif part == 'stopall':
    # ctrl+alt+x as a terminal sends it: ESC, then ctrl+x. The question must name the count, and Enter stops the job.
    t, ok = start_tui()
    step('TUI starts with the prompt', ok, t)
    job = start_job(t, '%claude {"hang": true}')
    step('the job is working', until(lambda: last_state(job) == 'working'), t)
    t.send('\x1b\x18')
    step('the stop-all question names the one job', t.expect('1 running agent job will stop', 30), t)
    t.send('\r')
    step('the job is stopped', until(lambda: last_state(job) == 'stopped'), t)

elif part == 'mention':
    # @name text goes to the one running job of that agent, and never to the model.
    t, ok = start_tui()
    step('TUI starts with the prompt', ok, t)
    job = start_job(t, '%claude {"hang": true}')
    step('the job is working', until(lambda: last_state(job) == 'working'), t)
    step('the @claude message is typed', type_text(t, '@claude a note for the job'), t)
    t.send('\r')
    # The job's events do not keep the text, so the answer is what shows the note reached the job: it turns idle after
    # one turn, and nothing else was sent.
    step('the job answers the note and is idle', until(lambda: last_state(job) == 'idle' and count(job, 'turn_end') == 1), t)
    step('the prompt is cleared', until(lambda: not on_screen(t.screen, 'a note for the job'), 20), t)

elif part == 'pause':
    # yukioshi jobs pause in a terminal, then %claude is refused and the text stays; unpause, then it starts.
    code, out = run_in_terminal(['jobs', 'pause'])
    step('jobs pause runs in a terminal', code == 0, None)
    t, ok = start_tui()
    step('TUI starts with the prompt', ok, t)
    before = job_folders()
    step('the command is typed', type_text(t, '%claude fix the failing test'), t)
    t.send('\r')
    step('the paused refusal shows', t.expect('Background agents are paused', 30), t)
    step('the text is kept in the input', t.expect('%claude fix the failing test'), t)
    code, out = run_in_terminal(['jobs', 'unpause'])
    step('jobs unpause runs in a terminal', code == 0, None)
    t.send('\r')
    step('the job starts after unpause', until(lambda: bool(job_folders() - before)), t)

elif part == 'checkin':
    # With agent_checkins on (every minute), a running job shows a "Still working" note on screen only.
    t, ok = start_tui()
    step('TUI starts with the prompt', ok, t)
    job = start_job(t, '%claude {"hang": true}')
    step('the job is working', until(lambda: last_state(job) == 'working'), t)
    # The timer ticks once a minute from the start of the terminal interface, so the first note can come about two minutes in.
    step('the check-in note shows', t.expect('Still working', 150), t)
    step('the note is not in the job events', 'Still working' not in json.dumps(events(job)), t)

else:
    print('FAIL unknown part ' + part, flush=True)
    sys.exit(2)

for t in tuis:
    if not t.exited:
        try:
            os.kill(t.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
