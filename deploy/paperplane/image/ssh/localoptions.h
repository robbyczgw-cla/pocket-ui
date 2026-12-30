/* SPDX-License-Identifier: MIT */
/* Dropbear's options for the guarded SSH server of the PaperPlaneOS image (build.sh). The first part is what the system's
 * own build sets, so ppssh, scp and sftp find what they expect. Everything else is Dropbear's default_options.h. */

/* One process per connection, forked from the listener: each keeps the name "dropbear", which ppssh looks for when it
 * stops the service, and shares the listener's lock (session.c). */
#define DROPBEAR_REEXEC 0
#define DROPBEAR_PIDFILE "/run/ppssh/pid"
#define DROPBEAR_X11FWD 0
#define DROPBEAR_SVR_AGENTFWD 0
#define DO_MOTD 0
#define DROPBEAR_SFTPSERVER 1
#define SFTPSERVER_PATH "/usr/sbin/sftp-server"
#define DEFAULT_PATH "/usr/bin:/bin"
#define DEFAULT_ROOT_PATH "/usr/sbin:/usr/bin:/sbin:/bin"

/* The password shown on the screen is the only way in (session.patch). The code for keys stays in: dropbearkey needs it. */
#define DROPBEAR_SVR_PASSWORD_AUTH 1
/* The lock and the checks before listening are in the standalone server. */
#define INETD_MODE 0
#define NON_INETD_MODE 1
