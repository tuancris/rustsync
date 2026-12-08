char *rustsync_start(void);
char *rustsync_request(const char *request);
char *rustsync_update(void);
void rustsync_free(char *response);
void rustsync_stop(void);