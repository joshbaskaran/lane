# Stage only. Package installation and socket activation are separate decisions.
.PHONY: stage
stage:
	@test -n "$(DESTDIR)" && test "$(DESTDIR)" != /
	install -Dm644 helper.py "$(DESTDIR)/usr/libexec/lane-routing/helper.py"
	install -Dm644 org.lane.routing.policy "$(DESTDIR)/usr/share/polkit-1/actions/org.lane.routing.policy"
	install -Dm644 lane-routing.conf "$(DESTDIR)/usr/lib/sysusers.d/lane-routing.conf"
	install -d "$(DESTDIR)/usr/lib/systemd/system"
	install -m644 lane-routing.socket lane-routing.service lane-routing-rollback.service "$(DESTDIR)/usr/lib/systemd/system/"
