/* SPDX-License-Identifier: Apache-2.0
 * For sdl_tests_state.rs: a window manager that does what a test needs and nothing else (Extended
 * Window Manager Hints 1.5 and ICCCM 4.1.4): one window's maximized, covering and iconic state.
 * No frames are drawn; a maximized window gets the screen less a bar of 24 pixels at the top. */
#include <X11/Xatom.h>
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static Display *d;
static Window root, win;
static int sw, sh;
/* The window's place without a state, and its states. */
static XRectangle own;
static int maximized, covers, iconic;

static Atom atom(const char *name) { return XInternAtom(d, name, False); }

static void set_long(Window w, const char *name, Atom type, long *v, int n) {
    XChangeProperty(d, w, atom(name), type, 32, PropModeReplace, (unsigned char *)v, n);
}

static void place(void) {
    XRectangle r = own;
    if (maximized) r = (XRectangle){0, 24, sw, sh - 24};
    if (covers) r = (XRectangle){0, 0, sw, sh};
    XMoveResizeWindow(d, win, r.x, r.y, r.width, r.height);
}

static void say(void) {
    long s[4], state[2] = {iconic ? IconicState : NormalState, None}, active = iconic ? None : win;
    int n = 0;
    if (maximized) s[n++] = atom("_NET_WM_STATE_MAXIMIZED_VERT"), s[n++] = atom("_NET_WM_STATE_MAXIMIZED_HORZ");
    if (covers) s[n++] = atom("_NET_WM_STATE_FULLSCREEN");
    if (iconic) s[n++] = atom("_NET_WM_STATE_HIDDEN");
    set_long(win, "WM_STATE", atom("WM_STATE"), state, 2);
    set_long(win, "_NET_WM_STATE", XA_ATOM, s, n);
    set_long(root, "_NET_ACTIVE_WINDOW", XA_WINDOW, &active, 1);
}

static void normal(void) {
    iconic = 0;
    XMapRaised(d, win);
    place();
    say();
    XSetInputFocus(d, win, RevertToPointerRoot, CurrentTime);
}

/* WM_SLOW: i300, it takes that many milliseconds to minimize a window; s300, to size one; x300, to maximize one. */
static void slow(char what) {
    const char *v = getenv("WM_SLOW");
    if (v && *v == what) usleep(atoi(v + 1) * 1000);
}

static void message(XClientMessageEvent *m) {
    if (m->window != win) return;
    if (m->message_type == atom("_NET_WM_STATE")) {
        for (int i = 1; i <= 2; i++) {
            Atom a = m->data.l[i];
            int *s = a == atom("_NET_WM_STATE_MAXIMIZED_VERT") ? &maximized : a == atom("_NET_WM_STATE_FULLSCREEN") ? &covers : 0;
#ifdef SLOW_MS
            if (s == &covers) usleep(SLOW_MS * 1000);
#endif
            const char *no = getenv("WM_REFUSES");
            if (no && (*no == 'm' ? s == &maximized : *no == 'c' && s == &covers)) s = 0;
            if (s == &maximized) slow('x');
            if (s) *s = m->data.l[0] == 2 ? !*s : m->data.l[0];
        }
        place();
        say();
    } else if (m->message_type == atom("WM_CHANGE_STATE") && m->data.l[0] == IconicState) {
        slow('i');
        iconic = 1;
        XUnmapWindow(d, win);
        say();
    } else if (m->message_type == atom("_NET_ACTIVE_WINDOW") && iconic) {
        normal();
    }
}

static int ignore(Display *display, XErrorEvent *e) { (void)display, (void)e; return 0; }

int main(int count, char **args) {
    if (!(d = XOpenDisplay(0))) return 1;
    if (count > 1) {
        /* Not the window manager: another client, which minimizes the window with this number, as a button would. */
        XIconifyWindow(d, strtoul(args[1], 0, 10), DefaultScreen(d));
        XSync(d, False);
        return 0;
    }
    XSetErrorHandler(ignore);
    root = DefaultRootWindow(d);
    sw = DisplayWidth(d, DefaultScreen(d)), sh = DisplayHeight(d, DefaultScreen(d));
    XSelectInput(d, root, SubstructureRedirectMask | SubstructureNotifyMask);
    long check = XCreateSimpleWindow(d, root, -1, -1, 1, 1, 0, 0, 0), area[4] = {0, 24, sw, sh - 24}, none = 0, one = 1;
    set_long(root, "_NET_SUPPORTING_WM_CHECK", XA_WINDOW, &check, 1);
    set_long(check, "_NET_SUPPORTING_WM_CHECK", XA_WINDOW, &check, 1);
    set_long(root, "_NET_WORKAREA", XA_CARDINAL, area, 4);
    set_long(root, "_NET_NUMBER_OF_DESKTOPS", XA_CARDINAL, &one, 1);
    set_long(root, "_NET_CURRENT_DESKTOP", XA_CARDINAL, &none, 1);
    long can[] = {atom("_NET_WM_STATE"), atom("_NET_WM_STATE_FULLSCREEN"), atom("_NET_WM_STATE_HIDDEN"), atom("_NET_ACTIVE_WINDOW"),
                  atom("_NET_WM_STATE_MAXIMIZED_VERT"), atom("_NET_WM_STATE_MAXIMIZED_HORZ")};
    set_long(root, "_NET_SUPPORTED", XA_ATOM, can, sizeof can / sizeof *can);
    XSync(d, False);
    puts("ready");
    fflush(stdout);
    for (XEvent e;;) {
        XNextEvent(d, &e);
        if (e.type == MapRequest) {
            if (win != e.xmaprequest.window) {
                win = e.xmaprequest.window;
                XWindowAttributes a;
                XGetWindowAttributes(d, win, &a);
                own = (XRectangle){a.x, a.y, a.width, a.height};
                maximized = covers = 0;
            }
            normal();
        } else if (e.type == ConfigureRequest) {
            XConfigureRequestEvent *c = &e.xconfigurerequest;
            if (c->window != win) {
                XWindowChanges w = {c->x, c->y, c->width, c->height, c->border_width, c->above, c->detail};
                XConfigureWindow(d, c->window, c->value_mask, &w);
                continue;
            }
            /* One that is maximized or covers the screen keeps its place. */
            if (maximized || covers) continue;
            slow('s');
            if (c->value_mask & CWX) own.x = c->x;
            if (c->value_mask & CWY) own.y = c->y;
            if (c->value_mask & CWWidth) own.width = c->width;
            if (c->value_mask & CWHeight) own.height = c->height;
            place();
        } else if (e.type == ClientMessage) {
            message(&e.xclient);
        } else if (e.type == DestroyNotify && e.xdestroywindow.window == win) {
            win = 0;
        }
        XFlush(d);
    }
}
