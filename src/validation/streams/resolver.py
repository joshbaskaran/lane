"""Fixed shared-resolver fixture embedded in validate-routing. Python 3.12+."""
import concurrent.futures
import errno
import http.client
import os
from pathlib import Path
import select
import socket
import ssl
import subprocess
import sys
import tempfile

# Run in a fresh interpreter so libc has no cached resolver configuration.
# Load the codec before restricting filesystem access to the private DNS config.
LOOKUP = """
import encodings.idna, os, socket, sys
os.chroot(sys.argv[1])
os.chdir('/')
try:
    rows = socket.getaddrinfo('lane.test.', 443, socket.AF_INET, socket.SOCK_STREAM)
except socket.gaierror as exc:
    if exc.errno != socket.EAI_AGAIN:
        raise
    print('blocked')
else:
    print(rows[0][4][0])
"""
TIMEOUT = 4
QUESTION = b'\x04lane\x04test\0\0\x01\0\x01'
ANSWER = b'\xc0\x0c\0\x01\0\x01\0\0\0\0\0\x04\xc0\x00\x02\x2a'


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def contexts(directory):
    cert = directory / 'cert.pem'
    key = directory / 'key.pem'
    subprocess.run([
        '/usr/bin/openssl', 'req', '-x509', '-newkey', 'ec',
        '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-nodes', '-days', '1',
        '-subj', '/CN=resolver.test', '-addext', 'subjectAltName=DNS:resolver.test',
        '-keyout', key, '-out', cert,
    ], check=True, timeout=TIMEOUT, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    server = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    server.load_cert_chain(cert, key)
    client = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    client.load_verify_locations(cafile=str(cert))
    return server, client


def wire(port, body, response=False):
    if port == 853:
        return len(body).to_bytes(2, 'big') + body
    first = (b'HTTP/1.1 200 OK' if response else
             b'POST /dns-query HTTP/1.1\r\nHost: resolver.test')
    return (first + b'\r\nContent-Type: application/dns-message\r\nContent-Length: '
            + str(len(body)).encode() + b'\r\nConnection: close\r\n\r\n' + body)


def exact(stream, length):
    data = bytearray()
    while len(data) < length:
        chunk = stream.recv(length - len(data))
        require(chunk, 'Truncated encrypted DNS exchange')
        data.extend(chunk)
    return data


def respond(listener, context, source, port, query, answer):
    connection, address = listener.accept()
    with connection:
        connection.settimeout(TIMEOUT)
        require(address[0] == source, 'Unexpected encrypted DNS source')
        with context.wrap_socket(connection, server_side=True) as stream:
            expected = wire(port, query)
            require(exact(stream, len(expected)) == expected, 'Invalid encrypted DNS request')
            stream.sendall(wire(port, answer, response=True))


def forward(family, target, port, context, query, answer):
    with socket.socket(family) as connection:
        connection.settimeout(TIMEOUT)
        connection.connect((target, port))
        with context.wrap_socket(connection, server_hostname='resolver.test') as stream:
            stream.sendall(wire(port, query))
            if port == 443:
                response = http.client.HTTPResponse(stream)
                response.begin()
                require(response.status == 200 and
                        response.getheader('Content-Type') == 'application/dns-message',
                        'Invalid DoH response headers')
                body = response.read()
            else:
                body = exact(stream, int.from_bytes(exact(stream, 2), 'big'))
            require(body == answer, 'Invalid DNS response')
            return body


def check_hostname(listener, server, client, family, target):
    def handshake():
        connection, _ = listener.accept()
        with connection:
            connection.settimeout(TIMEOUT)
            try:
                server.wrap_socket(connection, server_side=True).close()
            except ssl.SSLError:
                return
            raise RuntimeError('Unexpected TLS handshake with mismatched name')

    with concurrent.futures.ThreadPoolExecutor(1) as pool:
        receiver = pool.submit(handshake)
        with socket.socket(family) as connection:
            connection.settimeout(TIMEOUT)
            connection.connect((target, 853))
            try:
                client.wrap_socket(connection, server_hostname='wrong.test').close()
            except ssl.SSLCertVerificationError as exc:
                require(exc.verify_code == 62, 'Expected a TLS hostname mismatch')
            else:
                raise RuntimeError('Wrong resolver name accepted')
        receiver.result()


def denied(family, target, port):
    with socket.socket(family) as connection:
        connection.settimeout(TIMEOUT)
        require(connection.connect_ex((target, port)) == errno.ENETUNREACH,
                'Unexpected encrypted DNS route')


def run():
    client_ns, source, target, alternate, phase = sys.argv[1:]
    family = socket.AF_INET6 if ':' in target else socket.AF_INET
    # Bind in the receiver namespace. Sockets retain their namespace after setns.
    listeners = {}
    for host in (target, alternate):
        for port in (853, 443):
            listener = socket.socket(family)
            listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            listener.settimeout(TIMEOUT)
            listener.bind((host, port))
            listener.listen()
            listeners[host, port] = listener
    fd = os.open(client_ns, os.O_RDONLY)
    try:
        os.setns(fd, os.CLONE_NEWNET)
    finally:
        os.close(fd)
    with tempfile.TemporaryDirectory(dir='/tmp') as tmp, socket.socket(
            socket.AF_INET, socket.SOCK_DGRAM) as stub:
        root = Path(tmp) / 'root'
        (root / 'etc').mkdir(parents=True)
        (root / 'etc/resolv.conf').write_text(
            'nameserver 127.0.0.53\noptions attempts:1 timeout:3\n')
        (root / 'etc/nsswitch.conf').write_text('hosts: dns\n')
        stub.bind(('127.0.0.53', 53))
        stub.settimeout(TIMEOUT)
        if phase == 'recovery':
            server, client = contexts(Path(tmp))
            check_hostname(listeners[target, 853], server, client, family, target)
        for port in (853, 443):
            denied(family, alternate, port)
            with subprocess.Popen([sys.executable, '-IS', '-c', LOOKUP, root],
                                  stdout=subprocess.PIPE, text=True) as lookup:
                query, address = stub.recvfrom(512)
                require(query[4:6] == b'\0\x01' and query[12:] == QUESTION,
                        'Unexpected system resolver query')
                if phase == 'outage':
                    denied(family, target, port)
                    # Return SERVFAIL to libc, never retry in plaintext.
                    reply = query[:2] + b'\x81\x82' + query[4:]
                    expected = 'blocked'
                else:
                    answer = query[:2] + b'\x81\x80\0\x01\0\x01\0\0\0\0' + QUESTION + ANSWER
                    with concurrent.futures.ThreadPoolExecutor(1) as pool:
                        receiver = pool.submit(respond, listeners[target, port], server,
                                               source, port, query, answer)
                        reply = forward(family, target, port, client, query, answer)
                        receiver.result()
                    expected = '192.0.2.42'
                stub.sendto(reply, address)
                output, _ = lookup.communicate(timeout=TIMEOUT)
                require(lookup.returncode == 0 and output.strip() == expected,
                        'Unexpected getaddrinfo result')
        require(not select.select(list(listeners.values()), [], [], 0)[0],
                'Unintended encrypted DNS connection')


try:
    require(hasattr(os, 'setns'), 'Python 3.12+ with os.setns is required')
    run()
except Exception as error:
    sys.exit(f'{type(error).__name__}: {error}')
