#!/usr/bin/env python3
"""Prueba de la integración de shell: abre zsh y bash en un pty y comprueba las señales OSC 133 y 7.
Uso: python3 -I scripts/integracion/prueba.py   (sale con código distinto de 0 si algo falla)."""
import os, pty, re, select, shutil, sys, tempfile, time

AQUI = os.path.dirname(os.path.abspath(__file__))


def correr(argv, entorno, entrada, espera=1.5):
    pid, fd = pty.fork()
    if pid == 0:
        os.execvpe(argv[0], argv, entorno)
    salida = b""
    def leer(t):
        nonlocal salida
        fin = time.time() + t
        while time.time() < fin:
            r, _, _ = select.select([fd], [], [], 0.1)
            if r:
                try:
                    d = os.read(fd, 65536)
                except OSError:
                    return False
                if not d:
                    return False
                salida += d
        return True
    leer(espera)
    for linea in entrada:
        os.write(fd, linea.encode())
        leer(0.6)
    leer(0.5)
    try:
        os.close(fd)
    except OSError:
        pass
    try:
        os.waitpid(pid, 0)
    except ChildProcessError:
        pass
    return salida


def senales(b):
    return [m.decode() for m in re.findall(rb"\x1b\](133;[^\x07\x1b]*|7;[^\x07\x1b]*)(?:\x07|\x1b\\)", b)]


fallos = []


def comprobar(nombre, cond, detalle=""):
    print(("ok   " if cond else "FALLA"), nombre, "" if cond else detalle)
    if not cond:
        fallos.append(nombre)


def probar(shell):
    tmp = tempfile.mkdtemp()
    try:
        dir_raro = os.path.join(tmp, "carpeta rara ñ")
        os.mkdir(dir_raro)
        env = {"PATH": os.environ["PATH"], "HOME": tmp, "TERM": "xterm-256color", "DAK_PANE_ID": "3", "HOSTNAME": "maquina", "HOST": "maquina", "LANG": "C.UTF-8"}
        if shell == "zsh":
            open(os.path.join(tmp, ".zshrc"), "w").write("PROMPT='%%# '\n. %s/dak.zsh\n. %s/dak.zsh\n" % (AQUI, AQUI))
            env["ZDOTDIR"] = tmp
            argv = ["zsh", "-i"]
        else:
            rc = os.path.join(tmp, "rc")
            open(rc, "w").write("PS1='$ '\n. %s/dak.bash\n. %s/dak.bash\n" % (AQUI, AQUI))
            argv = ["bash", "--noprofile", "--rcfile", rc, "-i"]
        entrada = ["true\r", "false\r", "cd '%s'\r" % dir_raro, "echo hola\r", "sh -c 'exit 7'\r", "\r", "exit\r"]
        m = senales(correr(argv, env, entrada))
        print(shell, m)
        # Cada orden: C con su texto, luego D con su código; después A, 7 y B del prompt siguiente.
        tipos = [x.split(";")[0] + ";" + (x.split(";")[1] if x.startswith("133") else "") for x in m]
        comprobar(shell + ": una sola A por prompt (sin duplicados)", tipos.count("133;A") == 7, str(tipos))
        comprobar(shell + ": una sola B por prompt", tipos.count("133;B") == 7, str(tipos))
        cs = [x for x in m if x.startswith("133;C")]
        ds = [x for x in m if x.startswith("133;D")]
        comprobar(shell + ": C lleva la orden", [c.split("cmd=", 1)[1] for c in cs[:4]] == ["true", "false", "cd '%s'" % dir_raro, "echo hola"], str(cs))
        comprobar(shell + ": D lleva el código", ds[:5] == ["133;D;0", "133;D;1", "133;D;0", "133;D;0", "133;D;7"], str(ds))
        # El Enter vacío no genera C ni D, pero sí otro prompt (7 prompts, 5 órdenes con salida).
        # La última C es la de `exit`, que no vuelve a dar prompt (sin D).
        comprobar(shell + ": Enter vacío no genera C/D", len(cs) == 6 and len(ds) == 5, str((cs, ds)))
        sietes = [x for x in m if x.startswith("7;")]
        raro = "7;file://maquina" + dir_raro.replace(" ", "%20").replace("ñ", "%C3%B1")
        comprobar(shell + ": OSC 7 con la ruta codificada", raro in sietes, str(sietes))
        # Orden estricto de una orden: A ... C ... D ... A
        i = m.index("133;C;cmd=true")
        comprobar(shell + ": orden C, D, A, 7, B", m[i + 1:i + 5] == ["133;D;0", "133;A", "7;file://maquina" + os.getcwd(), "133;B"], str(m[i:i + 6]))
        # Sin DAK_PANE_ID no se emite nada.
        env.pop("DAK_PANE_ID")
        m2 = senales(correr(argv, env, ["true\r", "exit\r"]))
        comprobar(shell + ": sin DAK_PANE_ID no emite señales", m2 == [], str(m2))
    finally:
        shutil.rmtree(tmp)


def probar_prompt_command():
    """PROMPT_COMMAND previo de bash: vacío, sin `;`, con `;` final, con espacios y como array; y una
    trampa DEBUG previa con comillas simples."""
    casos = {
        "vacío": ("", False),
        "sin ;": ("PROMPT_COMMAND='echo PCX'\n", True),
        "con ; final": ("PROMPT_COMMAND='echo PCX;'\n", True),
        "con ; y espacios": ("PROMPT_COMMAND='echo PCX ;  '\n", True),
        "array": ("PROMPT_COMMAND=('echo PCX' 'true')\n", True),
        "DEBUG previa con comillas": ("trap 'echo DBGX' DEBUG\nPROMPT_COMMAND='echo PCX;'\n", True),
    }
    for nombre, (previo, eco) in casos.items():
        tmp = tempfile.mkdtemp()
        try:
            rc = os.path.join(tmp, "rc")
            open(rc, "w").write("PS1='$ '\n%s. %s/dak.bash\n" % (previo, AQUI))
            env = {"PATH": os.environ["PATH"], "HOME": tmp, "TERM": "xterm-256color", "DAK_PANE_ID": "3", "HOSTNAME": "maquina", "LANG": "C.UTF-8"}
            crudo = correr(["bash", "--noprofile", "--rcfile", rc, "-i"], env, ["echo hola\r", "exit\r"])
            m = senales(crudo)
            ok = b"syntax error" not in crudo and m.count("133;A") == 2 and "133;C;cmd=echo hola" in m and "133;D;0" in m
            if eco:
                ok = ok and crudo.count(b"PCX") >= 2  # el PROMPT_COMMAND previo sigue ejecutándose en cada prompt
            if "DEBUG" in nombre:
                ok = ok and b"DBGX" in crudo
            comprobar("bash PROMPT_COMMAND " + nombre, ok, str((m, crudo[-300:])))
        finally:
            shutil.rmtree(tmp)


def probar_histcontrol():
    """Con HISTCONTROL=ignoreboth una orden que empieza con espacio no entra en el historial: C debe
    llevar SU texto, no el de la orden anterior (y las repetidas, que tampoco entran, el suyo)."""
    tmp = tempfile.mkdtemp()
    try:
        rc = os.path.join(tmp, "rc")
        open(rc, "w").write("PS1='$ '\nHISTCONTROL=ignoreboth\n. %s/dak.bash\n" % AQUI)
        env = {"PATH": os.environ["PATH"], "HOME": tmp, "TERM": "xterm-256color", "DAK_PANE_ID": "3", "HOSTNAME": "maquina", "LANG": "C.UTF-8"}
        entrada = ["echo uno\r", " echo dos\r", "echo tres\r", "echo tres\r", " echo cuatro\r", "exit\r"]
        m = senales(correr(["bash", "--noprofile", "--rcfile", rc, "-i"], env, entrada))
        cs = [x.split("cmd=", 1)[1] for x in m if x.startswith("133;C")]
        esperado = ["echo uno", "echo dos", "echo tres", "echo tres", "echo cuatro", "exit"]
        comprobar("bash HISTCONTROL=ignoreboth: C lleva la orden con espacio inicial", [c.strip() for c in cs] == esperado, str(cs))
    finally:
        shutil.rmtree(tmp)


for s in ("zsh", "bash"):
    if shutil.which(s):
        probar(s)
if shutil.which("bash"):
    probar_prompt_command()
    probar_histcontrol()
sys.exit(1 if fallos else 0)
