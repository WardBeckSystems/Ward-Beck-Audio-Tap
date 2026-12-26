# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# A throw-away test exchange: Asterisk from Ubuntu, run apart from this code (GPL-2.0, not linked). Three extensions,
# 101, 102 and 103, with test passwords. It forgets its registrations when it stops, and starts again after 5 seconds.
FROM ubuntu:24.04
RUN apt-get update && apt-get install -y --no-install-recommends asterisk && rm -rf /var/lib/apt/lists/*
COPY pjsip.conf extensions.conf /etc/asterisk/
CMD ["sh", "-c", "while true; do rm -f /var/lib/asterisk/astdb.sqlite3; asterisk -f; sleep 5; done"]
