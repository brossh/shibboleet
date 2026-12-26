#ifndef VNC_SHIM_COMPAT_H
#define VNC_SHIM_COMPAT_H

/* The few POSIX pieces the shim uses, for Unix and Windows. */

#include <stdlib.h>
#include <string.h>
#include <stdarg.h>
#include <stdio.h>
#include <limits.h>
#include <stdatomic.h>

#ifdef _WIN32

#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <process.h>

#define strdup _strdup
#define SHIM_THREAD_LOCAL __declspec(thread)

typedef SOCKET shim_socket;
#define SHIM_NO_SOCKET INVALID_SOCKET
typedef _Atomic uintptr_t shim_atomic_socket;

static shim_socket shim_socket_dup(shim_socket sock)
{
	/* WSADuplicateSocket opens our own process by its number, which it forbids to everybody. */
	HANDLE copy = NULL;
	if (!DuplicateHandle(GetCurrentProcess(), (HANDLE)sock, GetCurrentProcess(), &copy, 0, FALSE, DUPLICATE_SAME_ACCESS))
		return INVALID_SOCKET;
	return (SOCKET)copy;
}
static void shim_socket_close(shim_socket sock) { closesocket(sock); }
static void shim_socket_shutdown(shim_socket sock) { shutdown(sock, SD_BOTH); }

typedef CRITICAL_SECTION pthread_mutex_t;
static void pthread_mutex_init(pthread_mutex_t* m, void* attr) { (void)attr; InitializeCriticalSection(m); }
static void pthread_mutex_destroy(pthread_mutex_t* m) { DeleteCriticalSection(m); }
static void pthread_mutex_lock(pthread_mutex_t* m) { EnterCriticalSection(m); }
static void pthread_mutex_unlock(pthread_mutex_t* m) { LeaveCriticalSection(m); }

typedef INIT_ONCE pthread_once_t;
#define PTHREAD_ONCE_INIT INIT_ONCE_STATIC_INIT
static BOOL CALLBACK shim_once_call(PINIT_ONCE once, PVOID param, PVOID* context)
{
	(void)once;
	(void)context;
	(*(void (**)(void))param)();
	return TRUE;
}
static void pthread_once(pthread_once_t* once, void (*init)(void))
{
	InitOnceExecuteOnce(once, shim_once_call, (PVOID)&init, NULL);
}

typedef HANDLE pthread_t;
struct shim_thread_start { void* (*run)(void*); void* arg; };
static unsigned __stdcall shim_thread_entry(void* param)
{
	struct shim_thread_start start = *(struct shim_thread_start*)param;
	free(param);
	start.run(start.arg);
	return 0;
}
static int pthread_create(pthread_t* thread, void* attr, void* (*run)(void*), void* arg)
{
	struct shim_thread_start* start = malloc(sizeof(*start));
	(void)attr;
	if (!start)
		return -1;
	start->run = run;
	start->arg = arg;
	*thread = (HANDLE)_beginthreadex(NULL, 0, shim_thread_entry, start, 0, NULL);
	if (*thread)
		return 0;
	free(start);
	return -1;
}
static void pthread_join(pthread_t thread, void** result)
{
	(void)result;
	WaitForSingleObject(thread, INFINITE);
	CloseHandle(thread);
}

static int vasprintf(char** out, const char* format, va_list args)
{
	va_list copy;
	int len;
	va_copy(copy, args);
	len = _vscprintf(format, copy);
	va_end(copy);
	*out = len < 0 ? NULL : malloc((size_t)len + 1);
	return *out ? vsnprintf(*out, (size_t)len + 1, format, args) : -1;
}

#else

#include <unistd.h>
#include <fcntl.h>
#include <sys/socket.h>
#include <pthread.h>

#define SHIM_THREAD_LOCAL _Thread_local

typedef int shim_socket;
#define SHIM_NO_SOCKET (-1)
typedef _Atomic int shim_atomic_socket;

static shim_socket shim_socket_dup(shim_socket sock) { return fcntl(sock, F_DUPFD_CLOEXEC, 0); }
static void shim_socket_close(shim_socket sock) { close(sock); }
static void shim_socket_shutdown(shim_socket sock) { shutdown(sock, SHUT_RDWR); }

#endif

#endif
