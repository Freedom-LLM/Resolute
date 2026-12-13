#include <stdio.h>
#include <unistd.h>
#include <sys/prctl.h>

int main(void) {
    printf("probe={\"uid\":%lu,\"effective\":%lu,\"no_new_privs\":%d}\n",
           (unsigned long)getuid(), (unsigned long)geteuid(),
           prctl(PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0));
    return 0;
}
