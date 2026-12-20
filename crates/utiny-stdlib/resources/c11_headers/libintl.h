#pragma once
char *gettext(const char *msgid);
char *dgettext(const char *domainname, const char *msgid);
char *dcgettext(const char *domainname, const char *msgid, int category);
char *bindtextdomain(const char *domainname, const char *dirname);
char *textdomain(const char *domainname);
#define _(String) gettext(String)
#define N_(String) String